//! Background of the combined density, and the residual z-map.

use rayon::iter::{IndexedParallelIterator, ParallelIterator};
use rayon::slice::ParallelSliceMut;

use super::density::{PerPolarity, Polarity};
use super::morph::{Octagon, closing, opening};
use super::noise::{Block, NoiseModel, median_of, robust_sigma};
use super::plane::Plane;

/// The background is estimated at quarter resolution.
pub(crate) const FACTOR: usize = 4;

/// Detail-less version of `D_w` from two estimators, at quarter resolution.
///
/// One large median makes false residuals at real corners and thin lines.
/// A residual counts only where the median and the morphology agree.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Background {
    width: usize,
    height: usize,
    median: Plane,
    morphology: PerPolarity<Plane>,
}

impl Background {
    /// Estimates the background of `d_w` with estimators of `radius`
    /// quarter-resolution pixels.
    pub(crate) fn estimate(d_w: &Plane, radius: usize) -> Self {
        let quarter = d_w.downscale(FACTOR);
        let octagon = Octagon::new(radius);
        let morphology = PerPolarity {
            up: closing(&opening(&quarter, octagon), octagon),
            down: opening(&closing(&quarter, octagon), octagon),
        };
        Self {
            width: d_w.width(),
            height: d_w.height(),
            median: median_filter(&quarter, radius),
            morphology,
        }
    }

    /// A background that another processor estimated, for a `width` ×
    /// `height` density plane.
    pub(crate) fn from_planes(
        width: usize,
        height: usize,
        median: Plane,
        morphology: PerPolarity<Plane>,
    ) -> Self {
        Self {
            width,
            height,
            median,
            morphology,
        }
    }

    /// Median background at quarter resolution.
    pub(crate) fn median(&self) -> &Plane {
        &self.median
    }

    /// Noise `σ_w` at the background level of each pixel. The lookup runs
    /// at quarter resolution; `σ_w` changes slowly with the level.
    pub(crate) fn sigma_map(&self, noise: &NoiseModel) -> Plane {
        self.median
            .map(|level| noise.sigma_w(level))
            .upsample(FACTOR, self.width, self.height)
    }

    /// How much wider the residual on the flat `blocks` spreads than
    /// `sigma` says; at least 1. Film grain is clumped over more pixels
    /// than the high-pass of the noise model sees, so that `σ` is too low
    /// and every `z` too high.
    pub(crate) fn grain_factor(&self, d_w: &Plane, sigma: &Plane, blocks: &[Block]) -> f32 {
        let (quarter_width, quarter_height) = (self.median.width(), self.median.height());
        let mut values: Vec<f32> = blocks
            .iter()
            .flat_map(|block| block.pixels(2))
            .map(|(x, y)| {
                let level = self.median.get(
                    (x / FACTOR).min(quarter_width - 1),
                    (y / FACTOR).min(quarter_height - 1),
                );
                (d_w.get(x, y) - level) / sigma.get(x, y)
            })
            .filter(|value| value.is_finite())
            .collect();
        robust_sigma(&mut values).map_or(1.0, |factor| factor.max(1.0))
    }

    /// Residual of `polarity` in units of the local noise `sigma`:
    /// the smaller residual of the two estimators, divided by `σ_w`.
    pub(crate) fn z_map(&self, d_w: &Plane, sigma: &Plane, polarity: Polarity) -> Plane {
        let sign = polarity.sign();
        let median = self.median.upsample(FACTOR, self.width, self.height);
        let morphology = self
            .morphology
            .get(polarity)
            .upsample(FACTOR, self.width, self.height);
        Plane::from_fn(self.width, self.height, |x, y| {
            let density = d_w.get(x, y);
            let median_residual = sign * (density - median.get(x, y));
            let morphology_residual = sign * (density - morphology.get(x, y));
            median_residual.min(morphology_residual) / sigma.get(x, y)
        })
    }
}

/// Median over a square window of `2 × radius + 1` pixels. At the edges
/// the window holds only the pixels inside the plane.
fn median_filter(plane: &Plane, radius: usize) -> Plane {
    let (width, height) = (plane.width(), plane.height());
    let mut data = vec![0.0; width * height];
    data.par_chunks_mut(width).enumerate().for_each_init(
        || Vec::with_capacity((2 * radius + 1).pow(2)),
        |window, (y, out)| {
            let rows = y.saturating_sub(radius)..(y + radius + 1).min(height);
            for (x, value) in out.iter_mut().enumerate() {
                let columns = x.saturating_sub(radius)..(x + radius + 1).min(width);
                window.clear();
                for row in rows.clone() {
                    window.extend_from_slice(&plane.row(row)[columns.clone()]);
                }
                // The window always holds the pixel itself, so the median exists.
                *value = median_of(window).unwrap_or(0.0);
            }
        },
    );
    Plane::from_data(width, height, data)
}

#[cfg(test)]
mod tests {
    use inverso_core::FilmBase;

    use super::super::density::Density;
    use super::super::test_support::{Random, negative};
    use super::*;

    #[test]
    fn median_filter_removes_a_small_peak_and_keeps_an_edge() {
        let plane = Plane::from_fn(12, 12, |x, y| match (x, y) {
            (3, 3) => 9.0,
            _ if x >= 6 => 1.0,
            _ => 0.0,
        });
        let median = median_filter(&plane, 1);
        assert_eq!(median.get(3, 3), 0.0);
        assert_eq!((median.get(5, 8), median.get(6, 8)), (0.0, 1.0));
    }

    #[test]
    fn neutral_spot_has_a_residual_on_the_density_up_path_only() {
        let base = FilmBase::try_new([0.8, 0.5, 0.3]).unwrap();
        let mut random = Random::new(9);
        let spot = |x: usize, y: usize| {
            let (dx, dy) = (x as f32 - 100.0, y as f32 - 80.0);
            if dx * dx + dy * dy <= 9.0 { 0.3 } else { 0.0 }
        };
        let image = negative(200, 160, &base, |x, y, _| {
            0.7 + spot(x, y) + 0.01 * random.gaussian()
        });
        let density = Density::new(&image, &base);
        let (noise, d_w) = NoiseModel::estimate(&density, 32, 16);
        let background = Background::estimate(&d_w, 5);
        let sigma = background.sigma_map(&noise);
        let up = background.z_map(&d_w, &sigma, Polarity::DensityUp);
        let down = background.z_map(&d_w, &sigma, Polarity::DensityDown);
        assert!(up.get(100, 80) > 15.0, "z up {}", up.get(100, 80));
        assert!(down.get(100, 80) < 0.0, "z down {}", down.get(100, 80));
    }
}
