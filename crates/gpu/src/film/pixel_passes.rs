//! Passes that calculate each pixel on its own.

use inverso_film_engine::film_chain::{FilmChainParams, FrontPass};
use inverso_film_engine::math::spectral::{CMF_X, CMF_Y, CMF_Z};
use wgpu::Buffer;

use crate::film::compute_pass::{ComputePass, CountParams, matrix_columns};
use crate::film::tables::{
    DensityCurves, Medium, film_medium, flatten_without_nan, is_uniform, narrow_to_f32,
};
use crate::film::{ChainImages, ChainRunner, Result};
use crate::shaders::film as shaders;

impl ChainRunner<'_> {
    /// Exposure of the film with the spectral table: `a` (RGB) to `b`.
    pub(super) fn run_hanatos(&self, images: &ChainImages, front: &FrontPass<'_>) -> Result {
        #[repr(C)]
        #[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
        struct Params {
            width: u32,
            height: u32,
            lut_size: u32,
            padding: u32,
            rgb_to_xyz: [[f32; 4]; 3],
        }
        let table =
            self.storage_buffer("film exposure table", &narrow_to_f32(&front.tc_lut.data))?;
        let pass = ComputePass {
            label: "film exposure",
            shader: shaders::HANATOS,
            params: Params {
                width: images.width,
                height: images.height,
                lut_size: front.tc_lut.size as u32,
                padding: 0,
                rgb_to_xyz: matrix_columns(&front.rgb_to_adapted_xyz),
            },
            buffers: &[&images.a, &table, &images.b],
            workgroups: self.item_workgroups(images.pixels()),
        };
        self.run_pass(&pass)
    }

    /// Logarithm of the exposure, in place in `b`.
    pub(super) fn run_log10(&self, images: &ChainImages) -> Result {
        let pass = ComputePass {
            label: "film log10",
            shader: shaders::LOG10,
            params: CountParams::new(images.pixels()),
            buffers: &[&images.b],
            workgroups: self.item_workgroups(images.pixels()),
        };
        self.run_pass(&pass)
    }

    /// Development of a film or a print: `b` (log exposure) to `a` (density).
    pub(super) fn run_density_curves(
        &self,
        images: &ChainImages,
        curves: &DensityCurves<'_>,
    ) -> Result {
        #[repr(C)]
        #[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
        struct Params {
            width: u32,
            height: u32,
            samples: u32,
            uniform_grid: u32,
        }
        let log_exposure =
            self.storage_buffer("film log exposure", &narrow_to_f32(curves.log_exposure))?;
        let densities =
            self.storage_buffer("film curves", &flatten_without_nan(curves.densities))?;
        let pass = ComputePass {
            label: "film density curves",
            shader: shaders::DENSITY_CURVES,
            params: Params {
                width: images.width,
                height: images.height,
                samples: curves.log_exposure.len() as u32,
                uniform_grid: u32::from(is_uniform(curves.log_exposure)),
            },
            buffers: &[&images.b, &log_exposure, &densities, &images.a],
            workgroups: self.item_workgroups(images.pixels()),
        };
        self.run_pass(&pass)
    }

    /// Exposure of the print: `a` (film density) to `b` (log exposure).
    pub(super) fn run_print_exposure(
        &self,
        images: &ChainImages,
        params: &FilmChainParams<'_>,
    ) -> Result {
        #[repr(C)]
        #[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
        struct Params {
            width: u32,
            height: u32,
            wavelengths: u32,
            normalization_factor: f32,
        }
        let film = film_medium(params);
        let [channels, base, illuminant] = self.lit_medium(&film, params.print_illuminant)?;
        let sensitivity = flatten_without_nan(params.print_sensitivity);
        let sensitivity = self.storage_buffer("print sensitivity", &sensitivity)?;
        let pass = ComputePass {
            label: "print exposure",
            shader: shaders::PRINT,
            params: Params {
                width: images.width,
                height: images.height,
                wavelengths: film.channels.len() as u32,
                normalization_factor: params.print_normalization_factor as f32,
            },
            buffers: &[
                &images.a,
                &channels,
                &base,
                &illuminant,
                &sensitivity,
                &images.b,
            ],
            workgroups: self.item_workgroups(images.pixels()),
        };
        self.run_pass(&pass)
    }

    /// Scan: `a` (density of `medium`) to `b` (linear RGB).
    pub(super) fn run_scan(
        &self,
        images: &ChainImages,
        params: &FilmChainParams<'_>,
        medium: &Medium<'_>,
    ) -> Result {
        #[repr(C)]
        #[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
        struct Params {
            width: u32,
            height: u32,
            wavelengths: u32,
            normalization: f32,
            xyz_to_rgb: [[f32; 4]; 3],
        }
        let [channels, base, illuminant] = self.lit_medium(medium, params.viewing_illuminant)?;
        let color_matching = |values| self.storage_buffer("color matching", values);
        let cmf_x = color_matching(&CMF_X)?;
        let cmf_y = color_matching(&CMF_Y)?;
        let cmf_z = color_matching(&CMF_Z)?;
        let pass = ComputePass {
            label: "film scan",
            shader: shaders::SCAN,
            params: Params {
                width: images.width,
                height: images.height,
                wavelengths: medium.channels.len() as u32,
                normalization: params.scan_normalization as f32,
                xyz_to_rgb: matrix_columns(params.scan_xyz_to_rgb),
            },
            buffers: &[
                &images.a,
                &channels,
                &base,
                &illuminant,
                &cmf_x,
                &cmf_y,
                &cmf_z,
                &images.b,
            ],
            workgroups: self.item_workgroups(images.pixels()),
        };
        self.run_pass(&pass)
    }

    /// Clamps the final RGB in `b`, and encodes it as sRGB if `encode_srgb` is on.
    pub(super) fn run_post_scan(&self, images: &ChainImages, encode_srgb: bool) -> Result {
        #[repr(C)]
        #[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
        struct Params {
            pixels: u32,
            encode_srgb: u32,
            padding: [u32; 2],
        }
        let pass = ComputePass {
            label: "film output",
            shader: shaders::POST_SCAN,
            params: Params {
                pixels: images.pixels(),
                encode_srgb: u32::from(encode_srgb),
                padding: [0; 2],
            },
            buffers: &[&images.b],
            workgroups: self.item_workgroups(images.pixels()),
        };
        self.run_pass(&pass)
    }

    /// The spectra that `spectral_light.wgsl` reads after the image.
    fn lit_medium(&self, medium: &Medium<'_>, illuminant: &[f64]) -> Result<[Buffer; 3]> {
        let (channels, base) = medium.without_nan();
        Ok([
            self.storage_buffer("dye density", &channels)?,
            self.storage_buffer("base density", &base)?,
            self.storage_buffer("illuminant", &narrow_to_f32(illuminant))?,
        ])
    }
}
