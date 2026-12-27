//! Curves and spectra in the form that the shaders read.

use inverso_film_engine::film_chain::FilmChainParams;

/// Density of a wavelength without data. Its light is then 0.
const OPAQUE_DENSITY: f32 = 1000.0;

/// Characteristic curves of a film or a print.
pub(super) struct DensityCurves<'a> {
    pub(super) log_exposure: &'a [f64],
    pub(super) densities: &'a [[f64; 3]],
}

/// Spectral density of the dyes and of the base of a film or a print.
pub(super) struct Medium<'a> {
    pub(super) channels: &'a [[f64; 3]],
    pub(super) base: &'a [f64],
}

pub(super) fn film_curves<'a>(params: &FilmChainParams<'a>) -> DensityCurves<'a> {
    DensityCurves {
        log_exposure: params.film_log_exposure,
        densities: params.film_density_curves_normalized,
    }
}

pub(super) fn print_curves<'a>(params: &FilmChainParams<'a>) -> DensityCurves<'a> {
    DensityCurves {
        log_exposure: params.print_log_exposure,
        densities: params.print_density_curves,
    }
}

pub(super) fn film_medium<'a>(params: &FilmChainParams<'a>) -> Medium<'a> {
    Medium {
        channels: params.film_channel_density,
        base: params.film_base_density,
    }
}

/// The print, or the film if the scanner reads the film.
pub(super) fn scanned_medium<'a>(params: &FilmChainParams<'a>) -> Medium<'a> {
    if params.scan_film {
        film_medium(params)
    } else {
        Medium {
            channels: params.print_channel_density,
            base: params.print_base_density,
        }
    }
}

pub(super) fn narrow_to_f32(values: &[f64]) -> Vec<f32> {
    values.iter().map(|value| *value as f32).collect()
}

/// Puts the rows one after the other. NaN becomes 0, because Metal compiles
/// shaders without support for NaN.
pub(super) fn flatten_without_nan(rows: &[[f64; 3]]) -> Vec<f32> {
    rows.iter()
        .flatten()
        .map(|value| if value.is_nan() { 0.0 } else { *value as f32 })
        .collect()
}

impl Medium<'_> {
    /// The densities of the dyes and of the base, without NaN.
    ///
    /// A profile has NaN at the wavelengths without a measured density, and the CPU
    /// does not add these wavelengths. A shader on Metal cannot find a NaN, but an
    /// opaque base gives the same result.
    pub(super) fn without_nan(&self) -> (Vec<f32>, Vec<f32>) {
        let base = self.base.iter().chain(std::iter::repeat(&f64::NAN));
        let base = self
            .channels
            .iter()
            .zip(base)
            .map(|(channels, base)| {
                if base.is_nan() || channels.iter().any(|value| value.is_nan()) {
                    OPAQUE_DENSITY
                } else {
                    *base as f32
                }
            })
            .collect();
        (flatten_without_nan(self.channels), base)
    }
}

/// Returns `true` if all steps between the values are equal. The curve shader then
/// calculates the position in the curve and does not search for it.
pub(super) fn is_uniform(values: &[f64]) -> bool {
    let [first, .., last] = values else {
        return true;
    };
    let step = (last - first) / (values.len() as f64 - 1.0);
    let tolerance = step.abs() * 1e-9 + 1e-12;
    values
        .iter()
        .enumerate()
        .all(|(index, value)| (value - (first + index as f64 * step)).abs() <= tolerance)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wavelength_with_a_missing_value_is_opaque() {
        let medium = Medium {
            channels: &[
                [0.1, 0.2, 0.3],
                [0.1, f64::NAN, 0.3],
                [0.1, 0.2, 0.3],
                [0.1, 0.2, 0.3],
            ],
            // The last wavelength has no base density at all.
            base: &[0.5, 0.5, f64::NAN],
        };

        let (channels, base) = medium.without_nan();

        assert_eq!(base, [0.5, OPAQUE_DENSITY, OPAQUE_DENSITY, OPAQUE_DENSITY]);
        assert_eq!(channels[3..6], [0.1, 0.0, 0.3]);
    }
}
