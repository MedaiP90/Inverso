use crate::backend::{ComputeBackend, PrintExposure, SpectralDensity};
use crate::math::exp10::exp10_inplace;
use crate::math::image::ImageBuf;
use crate::math::pchip3d::prepare_pchip_3d;
use crate::model::density_curves::max_density;
/// Printing stage: enlarge the film negative onto virtual paper.
///
/// Uses the pre-computed enlarger illuminant and exposure normalization factor.
use rayon::prelude::*;

use crate::params::RuntimeParams;
use crate::profile::Profile;
use crate::stages::cmy_lut::{LutRange, apply_pchip_lut, build_lut_grid};

/// What the printing stage needs, in addition to the film density and the backend.
#[derive(Clone, Copy)]
pub struct PrintInputs<'a> {
    pub film: &'a Profile,
    pub print: &'a Profile,
    pub params: &'a RuntimeParams,
    /// Filtered light of the enlarger.
    pub print_illuminant: &'a [f64],
    /// Calibrated factor that gives a gray card the correct exposure.
    pub exposure_factor: f64,
}

/// Run `print_spectral` on a `steps³` grid of CMY inputs that covers
/// `range`, then PCHIP-interpolate the full image against that LUT.
/// Port of Python's `_lut_service.spectral_compute_enlarger(use_lut=True)` path.
fn print_spectral_via_lut(
    cmy_film: &ImageBuf,
    exposure: &PrintExposure<'_>,
    range: &LutRange,
    backend: &dyn ComputeBackend,
) -> ImageBuf {
    let lut_image = backend.print_spectral(&build_lut_grid(range), exposure);
    // The PCHIP slopes are computed in f64 to match Python's f64 LUT type.
    let lut_f64: Vec<f64> = lut_image.data.iter().map(|&v| v as f64).collect();
    let prepared = prepare_pchip_3d(lut_f64, range.steps);
    apply_pchip_lut(cmy_film, &prepared, range, |raw| raw)
}

/// Range of the enlarger LUT: `data_min = -grain.density_min` and
/// `data_max = nanmax(film.density_curves, axis=0)` per channel.
/// Mirrors Python `PrintingStage.expose`.
fn enlarger_lut_range(film: &Profile, params: &RuntimeParams) -> LutRange {
    let gmin = params.film_render.grain.density_min;
    let data_min = [-gmin[0], -gmin[1], -gmin[2]];
    let mut data_max = max_density(&film.density_curves_f64());
    // Guard against an all-NaN column (shouldn't happen with real profiles).
    for c in 0..3 {
        if !data_max[c].is_finite() {
            data_max[c] = 1.0;
        }
        if data_max[c] <= data_min[c] {
            data_max[c] = data_min[c] + 1.0;
        }
    }
    LutRange {
        min: data_min,
        max: data_max,
        steps: params.settings.lut_resolution as usize,
    }
}

/// Expose with pre-calibrated illuminant and exposure factor.
///
/// Mirrors Python's `printing.expose` *exactly*, including the
/// double-log roundtrip:
///   log_raw_print = log10(max(raw_p * factor_midgray, 0) + 1e-10)
///   raw           = 10^log_raw_print * print_exposure
///   return         log10(max(raw, 0) + 1e-10)
/// The +1e-10 floor is applied at *both* log10s — collapsing them to a
/// single log10 of `max(raw_p * factor_midgray * print_exposure, 0) + 1e-10`
/// looks equivalent but doubles the epsilon contribution (the inner
/// 1e-10 survives the 10^x roundtrip and gets multiplied by
/// print_exposure before the outer 1e-10 is added). The discrepancy
/// is on the order of 1e-8 in log-space and is the seed of the print
/// stage's remaining parity drift.
pub fn expose_calibrated(
    cmy_film: &ImageBuf,
    inputs: &PrintInputs<'_>,
    backend: &dyn ComputeBackend,
) -> ImageBuf {
    let mut raw = integrate_print_exposure(cmy_film, inputs, backend);

    // With print_exposure=1 the operations still matter
    // because of the floor-and-add roundtrip noise.
    scale_print_exposure(&mut raw, inputs);
    raw
}

/// `log10(max(value, 0) + 1e-10)`, as in Python.
fn floor_log10(value: f64) -> f64 {
    (value.max(0.0) + 1e-10).log10()
}

/// Spectral integration of the film light → `log_raw_print` (Python parity).
///
/// `print_spectral` applies factor_midgray (exposure_factor) and the
/// inner log10(max(., 0) + 1e-10).
///
/// If `use_enlarger_lut` is set, evaluate the spectral function on
/// a `lut_resolution³` grid of cmy values (4913 nodes at the
/// default resolution=17) and PCHIP-interpolate per pixel.
/// Matches Python's `_lut_service.spectral_compute_enlarger`.
fn integrate_print_exposure(
    cmy_film: &ImageBuf,
    inputs: &PrintInputs<'_>,
    backend: &dyn ComputeBackend,
) -> ImageBuf {
    let PrintInputs { film, params, .. } = *inputs;
    let exposure = PrintExposure {
        film: SpectralDensity {
            channels: &film.channel_density_f64(),
            base: &film.data.base_density,
        },
        illuminant: inputs.print_illuminant,
        sensitivity: &inputs.print.sensitivity_f64(),
        normalization_factor: inputs.exposure_factor,
    };
    if params.settings.use_enlarger_lut {
        let range = enlarger_lut_range(film, params);
        print_spectral_via_lut(cmy_film, &exposure, &range, backend)
    } else {
        backend.print_spectral(cmy_film, &exposure)
    }
}

/// Calculate `floor_log10(10^log_raw * print_exposure)` for each value.
///
/// Calculate `10^x` for a chunk in an f64 buffer, then walk the buffer
/// once for the other operations. `exp10_inplace` is much faster
/// than `f64::powf` for each element.
fn scale_print_exposure(log_raw: &mut ImageBuf, inputs: &PrintInputs<'_>) {
    const BLOCK: usize = 1 << 16;
    let print_exposure = inputs.params.enlarger.print_exposure as f64;
    log_raw.data.par_chunks_mut(BLOCK).for_each(|chunk| {
        let mut linear: Vec<f64> = chunk.iter().map(|&v| v as f64).collect();
        exp10_inplace(&mut linear);
        for (out, &raw) in chunk.iter_mut().zip(&linear) {
            *out = floor_log10(raw * print_exposure) as f32;
        }
    });
}

/// Select the print density curves and the gamma that goes with them.
///
/// Mirrors Python `develop_print_morph` with an inactive morph: when the
/// profile carries a fitted `density_curves_model`, the print density curves
/// always come from evaluating it, interpolated at gamma 1. Upstream
/// 0.3.4 has no stored-curve print path at all; the fallback covers
/// model-less custom profiles and evaluation errors. It uses the RAW
/// (un-normalized) curves, with no nanmin subtraction.
pub(crate) fn print_density_curves(
    print: &Profile,
    params: &RuntimeParams,
    log_exposure: &[f64],
) -> (Vec<[f64; 3]>, f64) {
    if let Some(model) = print.data.density_curves_model.as_ref() {
        match crate::print_curves::evaluate_density_curves(log_exposure, model, print.is_positive())
        {
            Ok(curves) => return (curves, 1.0),
            Err(e) => {
                tracing::error!(error = %e, "print-curve model eval failed; using stored curves")
            }
        }
    }
    (
        print.density_curves_f64(),
        params.print_render.density_curve_gamma as f64,
    )
}

pub fn develop(
    log_raw_print: &ImageBuf,
    print: &Profile,
    params: &RuntimeParams,
    backend: &dyn ComputeBackend,
) -> ImageBuf {
    let log_exposure = print.log_exposure_f64();
    let (curves, gamma) = print_density_curves(print, params, &log_exposure);
    backend.density_curve_interp(log_raw_print, &log_exposure, &curves, gamma)
}

/// Full printing stage with pre-calibrated enlarger.
pub fn process_with_calibration(
    cmy_film: &ImageBuf,
    inputs: &PrintInputs<'_>,
    backend: &dyn ComputeBackend,
) -> ImageBuf {
    let log_raw = expose_calibrated(cmy_film, inputs, backend);
    develop(&log_raw, inputs.print, inputs.params, backend)
}
