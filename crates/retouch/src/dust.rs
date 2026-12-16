//! Detection of candidate dust pixels on the linear scan.
//!
//! Dust blocks light, so in the scan it is darker than its surroundings
//! for every film type: C-41, B&W, and E-6. Only the positive differs: the
//! inversion makes dust a light spot on a negative, while it stays a dark
//! spot on a slide. This step works on the scan data before the inversion,
//! so it always looks for dark spots and does not need the film type.

use inverso_core::{CHANNELS, LinearImage};
use rayon::prelude::*;

use crate::components::{BoundingBox, MarkedRun, Run, connected_components};
use crate::median::{LEVELS, separable_median};

/// Long side of a 24 MP 3:2 scan. The detection sizes are set for it and
/// scale with the long side, so 24 MP and 60 MP scans give similar results.
const REFERENCE_LONG_SIDE: f32 = 6000.0;

/// Median radius at the reference size. The separable median removes spots
/// up to about this width, so wider dust stays undetected.
const REFERENCE_RADIUS: f32 = 10.0;

/// Smallest median radius, for small images.
const MIN_RADIUS: usize = 4;

/// Smallest linear luminance. It keeps the logarithm finite for black pixels.
const MIN_LUMINANCE: f32 = 1e-6;

/// Side in pixels of the square tiles of the local noise estimate.
const NOISE_TILE: usize = 64;

/// Smallest local noise in log10 units. It stops noise-free areas from
/// marking every tiny dip, and it is above the median quantization step.
const NOISE_FLOOR: f32 = 0.003;

/// Scales the median absolute deviation to the standard deviation of
/// Gaussian noise.
const MAD_TO_SIGMA: f32 = 1.4826;

/// Strength of the dust removal, set for the roll.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum Strength {
    /// No detection.
    #[default]
    Off,
    Low,
    Medium,
    High,
}

impl Strength {
    /// Contrast threshold in multiples of the local noise, or `None` for `Off`.
    ///
    /// Only the threshold and the max area change with the strength; the
    /// median window does not. So a higher strength marks a superset of the
    /// pixels of a lower strength and does not find fewer spots.
    fn noise_multiple(self) -> Option<f32> {
        match self {
            Self::Off => None,
            Self::Low => Some(7.0),
            Self::Medium => Some(5.5),
            Self::High => Some(4.0),
        }
    }

    /// Max component area in multiples of the squared median radius. Larger
    /// components are image content. The limit leaves room for short hairs.
    fn max_area_factor(self) -> usize {
        match self {
            Self::Off => 0,
            Self::Low => 4,
            Self::Medium => 6,
            Self::High => 8,
        }
    }
}

/// One group of connected pixels that can be dust.
#[derive(Clone, Debug, PartialEq)]
pub struct DustCandidate {
    /// Index of the candidate in the detection result.
    pub id: usize,
    /// Run-length mask of the pixels, in row order.
    pub runs: Vec<Run>,
    /// Number of pixels.
    pub area: usize,
    pub bounding_box: BoundingBox,
    /// Highest darkening against the median-filtered image, in log10
    /// units (a density: 0.3 means half of the surrounding light).
    pub contrast: f32,
}

/// Finds candidate dust pixels in a linear camera-RGB scan.
///
/// Use the full-resolution scan after the flat-field correction and before
/// the inversion. The detection compares the log luminance with a
/// median-filtered copy: logarithms make the darkening of a speck, which
/// blocks a fraction of the light, the same in bright and dark areas. It
/// marks pixels that are darker than the median by more than a multiple of
/// the local noise, and keeps the connected groups of these pixels that are
/// small. The mean of the linear channels weights each channel by its
/// signal, so a dim channel (the blue channel under the orange mask of
/// C-41 film) adds little noise.
pub fn detect_dust(image: &LinearImage, strength: Strength) -> Vec<DustCandidate> {
    let Some(noise_multiple) = strength.noise_multiple() else {
        return Vec::new();
    };
    let (width, height) = (image.width(), image.height());
    let radius = median_radius(width.max(height));

    let luminance = log_luminance(image);
    let scale = LogScale::of(&luminance);
    let levels: Vec<u16> = luminance.par_iter().map(|&v| scale.level(v)).collect();
    let median: Vec<f32> = separable_median(&levels, width, height, radius)
        .into_par_iter()
        .map(|level| scale.value(level))
        .collect();

    let contrast = |index: usize| median[index] - luminance[index];
    let noise = NoiseMap::estimate(width, height, &contrast);
    let rows: Vec<Vec<MarkedRun>> = (0..height)
        .into_par_iter()
        .map(|y| {
            marked_runs(y, width, |x| {
                let value = contrast(y * width + x);
                (value > noise_multiple * noise.at(x, y)).then_some(value)
            })
        })
        .collect();

    let max_area = strength.max_area_factor() * radius * radius;
    let candidates: Vec<DustCandidate> = connected_components(&rows)
        .into_iter()
        .filter(|component| component.area <= max_area)
        .enumerate()
        .map(|(id, component)| DustCandidate {
            id,
            runs: component.runs,
            area: component.area,
            bounding_box: component.bounding_box,
            contrast: component.peak,
        })
        .collect();
    tracing::debug!(
        ?strength,
        radius,
        count = candidates.len(),
        "dust candidates"
    );
    candidates
}

/// Median radius for an image with the long side `long_side` in pixels.
fn median_radius(long_side: usize) -> usize {
    let scaled = (REFERENCE_RADIUS * long_side as f32 / REFERENCE_LONG_SIDE).round();
    (scaled as usize).max(MIN_RADIUS)
}

/// `log10` of the mean of the three channels of each pixel.
fn log_luminance(image: &LinearImage) -> Vec<f32> {
    let mut luminance = vec![0.0; image.width() * image.height()];
    luminance
        .par_chunks_exact_mut(image.width())
        .zip(image.par_rows())
        .for_each(|(out, row)| {
            for (value, rgb) in out.iter_mut().zip(row.as_chunks::<CHANNELS>().0) {
                let mean = rgb.iter().sum::<f32>() / CHANNELS as f32;
                *value = mean.max(MIN_LUMINANCE).log10();
            }
        });
    luminance
}

/// Linear map between log values and the quantization levels of the median.
struct LogScale {
    low: f32,
    step: f32,
}

impl LogScale {
    /// Spreads the levels over the value range of `values`.
    fn of(values: &[f32]) -> Self {
        let (low, high) = values
            .par_iter()
            .fold(
                || (f32::INFINITY, f32::NEG_INFINITY),
                |(low, high), &v| (low.min(v), high.max(v)),
            )
            .reduce(
                || (f32::INFINITY, f32::NEG_INFINITY),
                |(a, b), (c, d)| (a.min(c), b.max(d)),
            );
        let span = (high - low).max(f32::EPSILON);
        Self {
            low,
            step: span / (LEVELS - 1) as f32,
        }
    }

    fn level(&self, value: f32) -> u16 {
        // The clamp keeps the level below `LEVELS`, so it fits in `u16`.
        ((value - self.low) / self.step)
            .round()
            .clamp(0.0, (LEVELS - 1) as f32) as u16
    }

    fn value(&self, level: u16) -> f32 {
        self.low + f32::from(level) * self.step
    }
}

/// Robust noise level of the contrast in each tile of the image.
struct NoiseMap {
    columns: usize,
    sigmas: Vec<f32>,
}

impl NoiseMap {
    /// Takes the median absolute contrast of each tile. Dust and edges are
    /// few pixels of a tile, so they change the median little; fine texture
    /// raises it, which makes the detection more careful there.
    fn estimate(width: usize, height: usize, contrast: &(impl Fn(usize) -> f32 + Sync)) -> Self {
        let columns = width.div_ceil(NOISE_TILE);
        let rows = height.div_ceil(NOISE_TILE);
        let sigmas = (0..columns * rows)
            .into_par_iter()
            .map(|tile| {
                let (left, top) = ((tile % columns) * NOISE_TILE, (tile / columns) * NOISE_TILE);
                let mut deviations: Vec<f32> = (top..(top + NOISE_TILE).min(height))
                    .flat_map(|y| {
                        (left..(left + NOISE_TILE).min(width))
                            .map(move |x| contrast(y * width + x).abs())
                    })
                    .collect();
                let middle = deviations.len() / 2;
                let mad = *deviations.select_nth_unstable_by(middle, f32::total_cmp).1;
                (MAD_TO_SIGMA * mad).max(NOISE_FLOOR)
            })
            .collect();
        Self { columns, sigmas }
    }

    fn at(&self, x: usize, y: usize) -> f32 {
        self.sigmas[(y / NOISE_TILE) * self.columns + x / NOISE_TILE]
    }
}

/// Runs of row `y` where `mark` gives a contrast, with the peak of each run.
fn marked_runs(y: usize, width: usize, mark: impl Fn(usize) -> Option<f32>) -> Vec<MarkedRun> {
    let mut runs: Vec<MarkedRun> = Vec::new();
    let mut open: Option<MarkedRun> = None;
    for x in 0..=width {
        match (x < width).then(|| mark(x)).flatten() {
            Some(value) => {
                let current = open.get_or_insert(MarkedRun {
                    run: Run {
                        y: y as u32,
                        x_start: x as u32,
                        x_end: x as u32,
                    },
                    peak: value,
                });
                current.run.x_end = x as u32 + 1;
                current.peak = current.peak.max(value);
            }
            None => runs.extend(open.take()),
        }
    }
    runs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn median_radius_scales_with_long_side() {
        assert_eq!(median_radius(6000), 10);
        assert_eq!(median_radius(9504), 16);
        assert_eq!(median_radius(1000), MIN_RADIUS);
    }

    #[test]
    fn marked_runs_split_at_unmarked_pixels() {
        let values = [0.0, 0.5, 0.7, 0.0, 0.2];
        let runs = marked_runs(3, values.len(), |x| (values[x] > 0.0).then_some(values[x]));
        assert_eq!(runs.len(), 2);
        assert_eq!(
            runs[0].run,
            Run {
                y: 3,
                x_start: 1,
                x_end: 3
            }
        );
        assert_eq!(runs[0].peak, 0.7);
        assert_eq!(runs[1].run.x_start, 4);
        assert_eq!(runs[1].run.x_end, 5);
    }

    #[test]
    fn log_scale_round_trips_within_one_step() {
        let scale = LogScale::of(&[-3.0, 0.0]);
        let value = -1.2345;
        assert!((scale.value(scale.level(value)) - value).abs() <= scale.step);
    }
}
