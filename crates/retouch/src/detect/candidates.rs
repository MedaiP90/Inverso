//! Candidate steps of the detector: from the linear scan to the spot and
//! line candidates of both polarities.

use std::time::{Duration, Instant};

use inverso_core::{FilmBase, LinearImage};

use super::FilmAxis;
use super::background::Background;
use super::density::{Density, PerPolarity, Polarity};
use super::lines::{LineCandidate, line_candidates};
use super::noise::NoiseModel;
use super::params::{DetectParams, pixel_scale, scaled_px};
use super::plane::Plane;
use super::spots::spot_candidates;
use crate::components::Component;

/// Results of the candidate steps, with the planes that the region and
/// score step measures on.
#[derive(Clone, Debug)]
pub(crate) struct Candidates {
    pub density: Density,
    pub d_w: Plane,
    pub background: Background,
    /// Noise `σ_w` at the background level of each pixel, calibrated on
    /// the residual of the flat blocks.
    pub sigma: Plane,
    /// The calibration factor of `sigma`: the small-box high-pass of the
    /// noise model sees `sigma / grain_factor` on grain.
    pub grain_factor: f32,
    pub z_maps: PerPolarity<Plane>,
    pub spots: PerPolarity<Vec<Component>>,
    pub lines: PerPolarity<Vec<LineCandidate>>,
}

impl Candidates {
    /// Runs the candidate steps on `image`, the frame inside its crop.
    /// `scan_width` and `scan_height` are the size of the full scan; they
    /// set the pixel scale.
    pub(crate) fn find(
        image: &LinearImage,
        base: &FilmBase,
        film_axis: FilmAxis,
        scan_width: usize,
        scan_height: usize,
        params: &DetectParams,
    ) -> Self {
        Self::find_timed(
            image,
            base,
            film_axis,
            scan_width,
            scan_height,
            params,
            |_, _| {},
        )
    }

    /// [`Self::find`] that gives the time of each step to `record`.
    fn find_timed(
        image: &LinearImage,
        base: &FilmBase,
        film_axis: FilmAxis,
        scan_width: usize,
        scan_height: usize,
        params: &DetectParams,
        mut record: impl FnMut(&'static str, Duration),
    ) -> Self {
        let scale = pixel_scale(scan_width, scan_height);
        let mut timed = |step, start: Instant| record(step, start.elapsed());

        let start = Instant::now();
        let density = Density::new(image, base);
        let (noise, d_w) = NoiseModel::estimate(
            &density,
            scaled_px(params.noise_block_px as f32, scale),
            params.noise_bins,
        );
        timed("density and noise model", start);

        let start = Instant::now();
        let radius = scaled_px(params.background_radius_quarter_px, scale);
        let background = Background::estimate(&d_w, radius);
        let sigma = background.sigma_map(&noise);
        let grain_factor = background.grain_factor(&d_w, &sigma, noise.flat_blocks());
        let sigma = sigma.map(|value| value * grain_factor);
        let z_maps = PerPolarity::from_fn(|polarity| background.z_map(&d_w, &sigma, polarity));
        timed("background and z-maps", start);

        let start = Instant::now();
        let spots_of = |polarity| {
            spot_candidates(
                &d_w,
                &sigma,
                z_maps.get(polarity),
                &noise,
                polarity,
                params,
                scale,
            )
        };
        // The two passes run together: each alone does not use all cores.
        let (up, down) = rayon::join(
            || spots_of(Polarity::DensityUp),
            || spots_of(Polarity::DensityDown),
        );
        let spots = PerPolarity { up, down };
        timed("spot candidates", start);

        let start = Instant::now();
        let lines = line_candidates(&d_w, &sigma, &z_maps, &noise, film_axis, params, scale);
        timed("line candidates", start);

        Self {
            density,
            d_w,
            background,
            sigma,
            grain_factor,
            z_maps,
            spots,
            lines,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{Random, negative};
    use super::*;

    #[test]
    fn pixel_scale_comes_from_the_scan_size_not_the_tile_size() {
        let base = FilmBase::try_new([0.8, 0.5, 0.3]).unwrap();
        let mut random = Random::new(41);
        let image = negative(160, 120, &base, |_, _, _| 0.7 + 0.01 * random.gaussian());
        // A tile of a 24 MP scan: no candidates on grain alone.
        let found = Candidates::find(
            &image,
            &base,
            FilmAxis::Horizontal,
            6000,
            4000,
            &DetectParams::default(),
        );
        assert!(found.spots.up.is_empty() && found.spots.down.is_empty());
        assert!(found.lines.up.is_empty() && found.lines.down.is_empty());
    }

    /// Time of each step on a 24 MP frame. Run in release mode:
    /// `cargo test --release -p inverso-retouch -- --ignored --nocapture`.
    #[test]
    #[ignore = "timing on a 24 MP frame; run in release mode"]
    fn time_of_each_step_on_24_megapixels() {
        let base = FilmBase::try_new([0.8, 0.5, 0.3]).unwrap();
        let mut random = Random::new(43);
        let image = negative(6000, 4000, &base, |x, y, c| {
            let scene = 0.4 + 0.5 * ((x as f32 / 700.0).sin() * (y as f32 / 500.0).cos()).abs();
            let dust = if (x % 500 < 6) && (y % 400 < 6) {
                0.5
            } else {
                0.0
            };
            scene + 0.1 * c as f32 + dust + 0.015 * random.gaussian()
        });
        let mut total = Duration::ZERO;
        let found = Candidates::find_timed(
            &image,
            &base,
            FilmAxis::Horizontal,
            6000,
            4000,
            &DetectParams::default(),
            |step, time| {
                total += time;
                println!("{step}: {:.3} s", time.as_secs_f64());
            },
        );
        println!("total: {:.3} s", total.as_secs_f64());
        println!(
            "spots up {} down {}, lines up {} down {}",
            found.spots.up.len(),
            found.spots.down.len(),
            found.lines.up.len(),
            found.lines.down.len()
        );
    }
}
