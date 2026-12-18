//! Candidate steps of the detector: from the linear scan to the spot and
//! line candidates of both polarities.

use std::time::{Duration, Instant};

use inverso_core::{DefectFilters, FilmBase, FilterError, FilterJob, FilterPlane, LinearImage};

use super::FilmAxis;
use super::background::{self, Background};
use super::density::{Density, PerPolarity, Polarity};
use super::lines::{
    LineCandidate, line_components, line_factor, line_z, oriented_length, work_samples, work_scales,
};
use super::morph::Octagon;
use super::noise::NoiseModel;
use super::oriented::oriented_filter;
use super::params::{DetectParams, pixel_scale, scaled_px};
use super::plane::Plane;
use super::spots::{spot_octagon, spot_reach, spot_z};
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

/// The filter planes of the candidate steps, before the hysteresis.
struct Filtered {
    background: Background,
    sigma: Plane,
    grain_factor: f32,
    z_maps: PerPolarity<Plane>,
    spot_z: PerPolarity<Plane>,
    line_z: PerPolarity<Plane>,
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

    /// [`Self::find`] with the filter steps (background to line response)
    /// on `filters`, such as the GPU.
    ///
    /// # Errors
    ///
    /// Returns the error of `filters`, or an error if a plane of `filters`
    /// has the wrong size.
    pub(crate) fn find_with(
        image: &LinearImage,
        base: &FilmBase,
        film_axis: FilmAxis,
        scan_width: usize,
        scan_height: usize,
        params: &DetectParams,
        filters: &dyn DefectFilters,
    ) -> Result<Self, FilterError> {
        let scale = pixel_scale(scan_width, scan_height);
        let density = Density::new(image, base);
        let (noise, d_w) = noise_model(&density, params, scale);
        let filtered = filter_elsewhere(filters, &d_w, &noise, film_axis, params, scale)?;
        Ok(Self::from_filtered(density, d_w, filtered, params))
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
        let (noise, d_w) = noise_model(&density, params, scale);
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
        let spot_z_of = |polarity| {
            spot_z(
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
            || spot_z_of(Polarity::DensityUp),
            || spot_z_of(Polarity::DensityDown),
        );
        let spot_z = PerPolarity { up, down };
        timed("spot response", start);

        let start = Instant::now();
        let line_z = line_z(&d_w, &sigma, &z_maps, &noise, film_axis, params, scale);
        timed("line response", start);

        let start = Instant::now();
        let filtered = Filtered {
            background,
            sigma,
            grain_factor,
            z_maps,
            spot_z,
            line_z,
        };
        let candidates = Self::from_filtered(density, d_w, filtered, params);
        timed("hysteresis and skeletons", start);
        candidates
    }

    /// The candidates of the filter planes: hysteresis of the spot and line
    /// responses, and the skeleton measures of the lines.
    fn from_filtered(
        density: Density,
        d_w: Plane,
        filtered: Filtered,
        params: &DetectParams,
    ) -> Self {
        let spot_z = &filtered.spot_z;
        let spots = PerPolarity::from_fn(|polarity| {
            spot_z
                .get(polarity)
                .hysteresis(params.spot_z_high, params.spot_z_low)
        });
        let lines = line_components(&filtered.line_z, d_w.width(), d_w.height(), params);
        Self {
            density,
            d_w,
            background: filtered.background,
            sigma: filtered.sigma,
            grain_factor: filtered.grain_factor,
            z_maps: filtered.z_maps,
            spots,
            lines,
        }
    }
}

/// The noise model of `density` and the combined density `D_w`.
fn noise_model(density: &Density, params: &DetectParams, scale: f32) -> (NoiseModel, Plane) {
    NoiseModel::estimate(
        density,
        scaled_px(params.noise_block_px as f32, scale),
        params.noise_bins,
    )
}

/// Runs the filter steps on `filters`, with the same parameters as the
/// CPU steps of [`Candidates::find_timed`].
fn filter_elsewhere(
    filters: &dyn DefectFilters,
    d_w: &Plane,
    noise: &NoiseModel,
    film_axis: FilmAxis,
    params: &DetectParams,
    scale: f32,
) -> Result<Filtered, FilterError> {
    let (width, height) = (d_w.width(), d_w.height());
    let factor = line_factor(params);
    let (work_width, work_height) = (width.div_ceil(factor), height.div_ceil(factor));
    let flat_samples: Vec<(usize, usize)> = noise
        .flat_blocks()
        .iter()
        .flat_map(|block| block.pixels(2))
        .collect();
    let work_samples = work_samples(noise, factor, work_width, work_height);
    let radius = scaled_px(params.background_radius_quarter_px, scale);
    let spot_octagon = spot_octagon(params, scale);
    let line_scales = work_scales(params, scale);
    let oriented = oriented_filter(film_axis, params, oriented_length(params, scale));
    let sigma_w = |level| noise.sigma_w(level);
    let job = FilterJob {
        d_w: d_w.data(),
        width,
        height,
        sigma_w: &sigma_w,
        flat_samples: &flat_samples,
        work_samples: &work_samples,
        background_factor: background::FACTOR,
        median_radius: radius,
        background_octagon: Octagon::new(radius).lines_shape(),
        spot_octagon: spot_octagon.lines_shape(),
        spot_reach: spot_reach(spot_octagon),
        line_factor: factor,
        line_scales: &line_scales,
        oriented: &oriented,
    };
    let planes = filters.run(&job)?;

    let quarter = (
        width.div_ceil(background::FACTOR),
        height.div_ceil(background::FACTOR),
    );
    let pair = |[up, down]: [FilterPlane; 2], (w, h)| -> Result<PerPolarity<Plane>, FilterError> {
        Ok(PerPolarity {
            up: checked_plane(up, w, h)?,
            down: checked_plane(down, w, h)?,
        })
    };
    let background = Background::from_planes(
        width,
        height,
        checked_plane(planes.median, quarter.0, quarter.1)?,
        pair(planes.morphology, quarter)?,
    );
    Ok(Filtered {
        background,
        sigma: checked_plane(planes.sigma, width, height)?,
        grain_factor: planes.grain_factor,
        z_maps: pair(planes.z_maps, (width, height))?,
        spot_z: pair(planes.spot_z, (width, height))?,
        line_z: pair(planes.line_z, (work_width, work_height))?,
    })
}

/// `plane` as a [`Plane`], if it has `width` × `height` values.
fn checked_plane(plane: FilterPlane, width: usize, height: usize) -> Result<Plane, FilterError> {
    if (plane.width, plane.height) != (width, height) || plane.data.len() != width * height {
        return Err(format!(
            "a filter plane of {}x{} ({} values), expected {width}x{height}",
            plane.width,
            plane.height,
            plane.data.len()
        )
        .into());
    }
    Ok(Plane::from_data(width, height, plane.data))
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
