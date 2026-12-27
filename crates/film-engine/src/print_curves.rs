//! Print density curves from the parametric model of a print profile.
//!
//! Port of `_evaluate_fitted_density` in upstream `spektrafilm/utils/morph_curves.py`.
//! Each channel's density is `sum_i A_i * Phi((x - mu_i) / sigma_i)`, where
//! `Phi` is the standard-normal CDF (sign-flipped for positive stocks).

use crate::Error;
use crate::profile::DensityCurvesModel;

/// Standard-normal CDF — cephes `ndtr` (the implementation behind
/// `scipy.stats.norm.cdf`), piecewise on `erf`/`erfc` for precision.
fn norm_cdf(a: f64) -> f64 {
    const SQRTH: f64 = std::f64::consts::FRAC_1_SQRT_2; // sqrt(1/2)
    let x = a * SQRTH;
    let z = x.abs();
    if z < SQRTH {
        0.5 + 0.5 * libm::erf(x)
    } else {
        let y = 0.5 * libm::erfc(z);
        if x > 0.0 { 1.0 - y } else { y }
    }
}

/// Evaluate one channel's density at every `log_exposure` sample.
fn evaluate_channel_density(
    log_exposure: &[f64],
    centers: &[f64],
    amplitudes: &[f64],
    sigmas: &[f64],
    positive: bool,
) -> Vec<f64> {
    let mut out = vec![0.0f64; log_exposure.len()];
    for ((&mu, &a), &s) in centers.iter().zip(amplitudes).zip(sigmas) {
        for (o, &x) in out.iter_mut().zip(log_exposure) {
            let z = (x - mu) / s;
            *o += a * norm_cdf(if positive { -z } else { z });
        }
    }
    out
}

/// Evaluate the print density curves from the fitted model, returning
/// `[n_samples][3]` curves ready for `density_curve_interp`.
///
/// # Errors
///
/// Returns an error on an unsupported model type, and on a model that is not
/// three RGB channels with consistent per-channel array shapes.
pub fn evaluate_density_curves(
    log_exposure: &[f64],
    model: &DensityCurvesModel,
    positive: bool,
) -> Result<Vec<[f64; 3]>, Error> {
    // The port implements only the Gaussian-CDF model: upstream 0.3.4 calls
    // it "cdfs", upstream dev renames it "norm_cdfs" (identical formula —
    // dev's `_GAUSS_MODEL_TYPES = ('norm_cdfs',)`); the B&W profiles carry
    // the new name. The skewed "sept_norm_cdfs" variant would evaluate
    // wrongly as Gaussian — refuse rather than emit silently-wrong densities.
    if model.model_type != "cdfs" && model.model_type != "norm_cdfs" {
        return Err(Error::UnsupportedDensityCurvesModel {
            model_type: model.model_type.clone(),
        });
    }
    if model.n_layers() == 0 {
        return Err(Error::InvalidDensityCurvesModel {
            reason: "the fitted model has no layers".into(),
        });
    }
    if model.n_channels() != 3 {
        return Err(Error::InvalidDensityCurvesModel {
            reason: format!("expected 3 channels, got {}", model.n_channels()),
        });
    }
    let n_layers = model.n_layers();
    for (name, rows) in [
        ("centers", &model.centers),
        ("amplitudes", &model.amplitudes),
        ("sigmas", &model.sigmas),
    ] {
        if rows.len() != 3 || rows.iter().any(|r| r.len() != n_layers) {
            return Err(Error::InvalidDensityCurvesModel {
                reason: format!("{name} must be 3×{n_layers}"),
            });
        }
    }
    let mut out = vec![[0.0f64; 3]; log_exposure.len()];
    for channel in 0..3 {
        let column = evaluate_channel_density(
            log_exposure,
            &model.centers[channel],
            &model.amplitudes[channel],
            &model.sigmas[channel],
            positive,
        );
        for (row, &density) in out.iter_mut().zip(&column) {
            row[channel] = density;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The port only implements the Gaussian `cdfs` model; any other
    /// `model_type` must be refused rather than evaluated as Gaussian.
    #[test]
    fn unknown_model_type_gives_an_error() {
        let model = DensityCurvesModel {
            model_type: "sept_norm_cdfs".into(),
            centers: vec![vec![0.0; 3]; 3],
            amplitudes: vec![vec![1.0; 3]; 3],
            sigmas: vec![vec![1.0; 3]; 3],
        };

        let err = evaluate_density_curves(&[0.0, 1.0], &model, false).unwrap_err();

        assert!(
            matches!(&err, Error::UnsupportedDensityCurvesModel { model_type } if model_type == "sept_norm_cdfs"),
            "{err}"
        );
    }
}
