//! Spot candidates (dust): top-hats of the combined density.

use super::density::Polarity;
use super::morph::{Octagon, erode, white_top_hat};
use super::noise::{Block, NoiseModel, median_of};
use super::params::{DetectParams, scaled_px};
use super::plane::Plane;
#[cfg(test)]
use crate::components::Component;

/// Finds the spots of `polarity` in `d_w`: the top-hat response in units
/// of the local noise `sigma`, with hysteresis.
///
/// The top-hat uses the largest spot octagon only. It holds the smaller
/// octagons, so without the lift below its top-hat is exactly the maximum
/// over all radii, and the lift only removes the grain floor.
///
/// A pixel also needs the residual of the z-map (`z_map`): the estimators
/// must agree, as for the residual itself.
#[cfg(test)]
pub(crate) fn spot_candidates(
    d_w: &Plane,
    sigma: &Plane,
    z_map: &Plane,
    noise: &NoiseModel,
    polarity: Polarity,
    params: &DetectParams,
    scale: f32,
) -> Vec<Component> {
    spot_z(d_w, sigma, z_map, noise, polarity, params, scale)
        .hysteresis(params.spot_z_high, params.spot_z_low)
}

/// The spot response of `polarity` in units of the local noise, before
/// the hysteresis of [`spot_candidates`].
pub(crate) fn spot_z(
    d_w: &Plane,
    sigma: &Plane,
    z_map: &Plane,
    noise: &NoiseModel,
    polarity: Polarity,
    params: &DetectParams,
    scale: f32,
) -> Plane {
    let sign = polarity.sign();
    let signed = Plane::from_fn(d_w.width(), d_w.height(), |x, y| sign * d_w.get(x, y));
    let octagon = spot_octagon(params, scale);
    let response = lifted_top_hat(&signed, octagon, sigma, noise.flat_blocks());
    Plane::from_fn(d_w.width(), d_w.height(), |x, y| {
        (response.get(x, y) / sigma.get(x, y)).min(z_map.get(x, y))
    })
}

/// The octagon of the spot top-hat: the largest spot radius.
pub(crate) fn spot_octagon(params: &DetectParams, scale: f32) -> Octagon {
    let radius = params.spot_radii_px.iter().copied().fold(0.0, f32::max);
    Octagon::new(scaled_px(radius, scale))
}

/// Longest flood path of the top-hat reconstruction that must be exact.
/// A shape that holds the octagon floods back from its eroded core, which
/// is at most two octagon sizes away.
pub(crate) fn spot_reach(octagon: Octagon) -> usize {
    2 * octagon.extent()
}

/// White top-hat by reconstruction from a lifted erosion.
///
/// On grain, the erosion of a large octagon follows the grain minima: it
/// is about 2.5 `σ` below the grain, so a plain top-hat starts at 2.5 `σ`.
/// The lift is the median erosion depth on the flat noise blocks. The
/// marker is the erosion plus the lift (not above the plane), so the
/// reconstruction gets back to the grain level and the top-hat starts at
/// about 0 everywhere, also on and near large shapes.
fn lifted_top_hat(plane: &Plane, octagon: Octagon, sigma: &Plane, blocks: &[Block]) -> Plane {
    let eroded = erode(plane, octagon);
    let lift = median_on_blocks(blocks, |x, y| {
        (plane.get(x, y) - eroded.get(x, y)) / sigma.get(x, y)
    });
    let marker = Plane::from_fn(plane.width(), plane.height(), |x, y| {
        (eroded.get(x, y) + lift * sigma.get(x, y)).min(plane.get(x, y))
    });
    white_top_hat(plane, &marker, spot_reach(octagon))
}

/// Median of `value` on the blocks (every second pixel); 0 without blocks.
fn median_on_blocks(blocks: &[Block], value: impl Fn(usize, usize) -> f32) -> f32 {
    let mut values: Vec<f32> = blocks
        .iter()
        .flat_map(|block| block.pixels(2))
        .map(|(x, y)| value(x, y))
        .filter(|value| value.is_finite())
        .collect();
    median_of(&mut values).unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use inverso_core::FilmBase;

    use super::super::background::Background;
    use super::super::density::Density;
    use super::super::plane::contains;
    use super::super::test_support::{Random, negative};
    use super::*;

    /// Spots of a gray frame with grain and one disc of `diameter` px and
    /// density change `delta` at (100, 100).
    fn spots_of_disc(diameter: f32, delta: f32, polarity: Polarity) -> Vec<Component> {
        let base = FilmBase::try_new([0.8, 0.5, 0.3]).unwrap();
        let mut random = Random::new(17);
        let radius = diameter / 2.0;
        let image = negative(200, 200, &base, |x, y, _| {
            let (dx, dy) = (x as f32 + 0.5 - 100.0, y as f32 + 0.5 - 100.0);
            let disc = if dx * dx + dy * dy <= radius * radius {
                delta
            } else {
                0.0
            };
            0.7 + disc + 0.01 * random.gaussian()
        });
        let density = Density::new(&image, &base);
        let (noise, d_w) = NoiseModel::estimate(&density, 32, 16);
        let background = Background::estimate(&d_w, 5);
        let sigma = background.sigma_map(&noise);
        let z_map = background.z_map(&d_w, &sigma, polarity);
        spot_candidates(
            &d_w,
            &sigma,
            &z_map,
            &noise,
            polarity,
            &DetectParams::default(),
            1.0,
        )
    }

    #[test]
    fn small_spot_is_found_on_its_polarity_path_only() {
        let up = spots_of_disc(5.0, 0.3, Polarity::DensityUp);
        assert_eq!(up.len(), 1, "{up:?}");
        assert!(contains(&up[0], 100, 100));
        assert!(spots_of_disc(5.0, 0.3, Polarity::DensityDown).is_empty());

        let down = spots_of_disc(5.0, -0.3, Polarity::DensityDown);
        assert_eq!(down.len(), 1, "{down:?}");
        assert!(spots_of_disc(5.0, -0.3, Polarity::DensityUp).is_empty());
    }

    #[test]
    fn large_plateau_is_not_a_spot() {
        let found = spots_of_disc(40.0, 0.3, Polarity::DensityUp);
        assert!(
            found.is_empty(),
            "{:?}",
            found
                .iter()
                .map(|c| (c.area, c.bounding_box, c.peak))
                .collect::<Vec<_>>()
        );
    }
}
