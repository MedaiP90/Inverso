use crate::backend::ComputeBackend;
use crate::math::colorspace::ColorSpace;
use crate::math::image::ImageBuf;
use crate::math::spectral::TcLut;
/// Filming stage: expose the digital image onto virtual film.
///
/// Full Hanatos2025 path: RGB → XYZ → xy chromaticity → tc coordinates →
/// 2D LUT lookup (spectra × sensitivity) → per-channel film raw exposure.
use rayon::prelude::*;

use crate::model::couplers::DensityCorrection;
use crate::model::density_curves::{max_density, normalize_density_curves};

use crate::params::{FilmRenderingParams, RuntimeParams};
use crate::profile::Profile;

/// Compute pixel size in micrometers from film format and image dimensions.
pub fn pixel_size_um(film_format_mm: f32, width: u32, height: u32) -> f32 {
    film_format_mm * 1000.0 / width.max(height) as f32
}

/// What the film exposure needs, in addition to the image and the backend.
#[derive(Clone, Copy)]
pub struct ExposeInputs<'a> {
    pub params: &'a RuntimeParams,
    /// Table of the Hanatos2025 upsampler.
    pub tc_lut: &'a TcLut,
    /// Light source of the Hanatos2025 upsampler.
    pub front_illuminant: &'a [f32],
    pub input_color_space: ColorSpace,
}

/// Expose: convert RGB to the log10 of the film raw exposure.
pub fn expose(
    image: &ImageBuf,
    inputs: &ExposeInputs<'_>,
    backend: &dyn ComputeBackend,
) -> ImageBuf {
    let params = inputs.params;
    let raw = backend.hanatos2025_rgb_to_raw(
        image,
        inputs.tc_lut,
        inputs.input_color_space,
        inputs.front_illuminant,
    );
    let mut raw = apply_optical_effects(raw, params, backend);
    to_log_exposure(&mut raw);
    raw
}

/// Apply the effects of the camera lens and of the film base on the linear exposure.
///
/// Order mirrors Python filming: boost → lens_blur → halation.
fn apply_optical_effects(
    mut raw: ImageBuf,
    params: &RuntimeParams,
    backend: &dyn ComputeBackend,
) -> ImageBuf {
    let camera = &params.camera;
    let halation = &params.film_render.halation;
    let pix_um = pixel_size_um(camera.film_format_mm, raw.width, raw.height);

    // Reconstruct pre-clip highlight irradiance before the optical-scatter
    // effects. No-op when boost_ev == 0.
    if halation.boost_ev != 0.0 {
        raw = crate::model::diffusion::boost_highlights(
            &raw,
            halation.boost_ev as f64,
            halation.boost_range as f64,
            halation.protect_ev as f64,
        );
    }
    if camera.lens_blur_um > 0.0 {
        raw = crate::model::diffusion::apply_gaussian_blur_um(
            &raw,
            camera.lens_blur_um,
            pix_um,
            backend,
        );
    }
    if halation.active {
        raw = crate::model::diffusion::apply_halation_um(&raw, pix_um, &halation.to_model());
    }
    raw
}

/// Convert to log10 exposure. Mirror Python's
/// `np.log10(np.fmax(raw, 0.0) + 1e-10)` exactly — adding 1e-10
/// after the floor-at-zero shifts every value by a constant in
/// log-space and is *not* the same as `log10(max(raw, 1e-10))`.
fn to_log_exposure(raw: &mut ImageBuf) {
    let zero = 0.0;
    let eps = 1e-10;
    raw.data.par_iter_mut().for_each(|v| {
        *v = ((*v).max(zero) + eps).log10();
    });
}

/// Develop: log_raw → density_cmy via density curves + DIR couplers + grain.
pub fn develop(
    log_raw: &ImageBuf,
    film: &Profile,
    params: &RuntimeParams,
    backend: &dyn ComputeBackend,
) -> ImageBuf {
    let pix_um = pixel_size_um(params.camera.film_format_mm, log_raw.width, log_raw.height);
    // f64 chain for Python parity — curves are f64 in the profile JSON.
    // Filming.develop uses NORMALIZED curves (Python `develop` subtracts nanmin).
    let norm_curves = normalize_density_curves(&film.density_curves_f64());
    let mut density_cmy = backend.density_curve_interp(
        log_raw,
        &film.log_exposure_f64(),
        &norm_curves,
        params.film_render.density_curve_gamma as f64,
    );

    if params.film_render.dir_couplers.active {
        density_cmy = apply_dir_couplers(
            &density_cmy,
            log_raw,
            film,
            &params.film_render,
            pix_um,
            backend,
        );
    }

    let grain = &params.film_render.grain;
    if grain.active {
        density_cmy = crate::model::grain::apply_grain_to_density(
            &density_cmy,
            pix_um,
            &grain.to_model(),
            max_density(&norm_curves),
            backend,
        );
    }

    density_cmy
}

/// Correct the density for the inhibitor that each layer releases.
fn apply_dir_couplers(
    density_cmy: &ImageBuf,
    log_raw: &ImageBuf,
    film: &Profile,
    film_render: &FilmRenderingParams,
    pix_um: f32,
    backend: &dyn ComputeBackend,
) -> ImageBuf {
    let dir = &film_render.dir_couplers;
    let correction = DensityCorrection {
        log_exposure: &film.log_exposure_f32(),
        density_curves: &film.density_curves_f32(),
        couplers_matrix: crate::model::couplers::compute_dir_couplers_matrix(
            dir.gamma_samelayer_rgb,
            dir.gamma_interlayer_r_to_gb,
            dir.gamma_interlayer_g_to_rb,
            dir.gamma_interlayer_b_to_rg,
            dir.inhibition_samelayer,
            dir.inhibition_interlayer,
        ),
        amount: dir.amount,
        diffusion_size_um: dir.diffusion_size_um,
        diffusion_tail_um: dir.diffusion_tail_um,
        diffusion_tail_weight: dir.diffusion_tail_weight,
        positive: film.is_positive(),
        gamma_factor: film_render.density_curve_gamma,
    };
    crate::model::couplers::apply_density_correction(
        density_cmy,
        log_raw,
        pix_um,
        &correction,
        backend,
    )
}
