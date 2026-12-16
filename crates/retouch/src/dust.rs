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
use crate::filter::{FilterLimits, LineLimits, ScanMaps};
use crate::mask::DustMask;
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
    /// Detection and filter thresholds, or `None` for `Off`.
    ///
    /// The median window does not change with the strength. Each threshold
    /// gets looser from `Low` to `High`, so a higher strength keeps a
    /// superset of the spots of a lower strength.
    fn thresholds(self) -> Option<Thresholds> {
        let (noise_multiple, filter) = match self {
            Self::Off => return None,
            Self::Low => (
                7.0,
                FilterLimits {
                    min_area_factor: 0.12,
                    max_spot_area_factor: 4.0,
                    min_roundness: 0.55,
                    max_spot_elongation: 1.8,
                    lines: None,
                    max_rival_fraction: 0.01,
                },
            ),
            Self::Medium => (
                5.5,
                FilterLimits {
                    min_area_factor: 0.06,
                    max_spot_area_factor: 6.0,
                    min_roundness: 0.45,
                    max_spot_elongation: 2.2,
                    lines: None,
                    max_rival_fraction: 0.02,
                },
            ),
            Self::High => (
                4.0,
                FilterLimits {
                    min_area_factor: 0.03,
                    max_spot_area_factor: 8.0,
                    min_roundness: 0.35,
                    max_spot_elongation: 2.6,
                    lines: Some(LineLimits {
                        min_aspect: 15.0,
                        max_area_factor: 80.0,
                    }),
                    max_rival_fraction: 0.04,
                },
            ),
        };
        Some(Thresholds {
            noise_multiple,
            filter,
        })
    }
}

/// Thresholds of one strength.
struct Thresholds {
    /// Contrast threshold in multiples of the local noise.
    noise_multiple: f32,
    filter: FilterLimits,
}

/// One group of connected pixels that looks like dust, a scratch, or a hair.
#[derive(Clone, Debug, PartialEq)]
pub struct DustCandidate {
    /// Index of the spot in the mask.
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

/// Finds dust, scratches, and hairs in a linear camera-RGB scan and returns
/// their mask.
///
/// Use the full-resolution scan after the flat-field correction and before
/// the inversion. The detection compares the log luminance with a
/// median-filtered copy: logarithms make the darkening of a speck, which
/// blocks a fraction of the light, the same in bright and dark areas. It
/// marks pixels that are darker than the median by more than a multiple of
/// the local noise, and groups them into connected candidates. The mean of
/// the linear channels weights each channel by its signal, so a dim channel
/// (the blue channel under the orange mask of C-41 film) adds little noise.
///
/// A shape filter then keeps only small round spots and, at `High`, thin
/// long lines (scratches and hairs), that do not sit in fine texture and
/// do not follow an image edge. Pen strokes and line art look like hairs,
/// so the lower strengths keep no lines.
pub fn detect_dust(image: &LinearImage, strength: Strength) -> DustMask {
    let (width, height) = (image.width(), image.height());
    let Some(thresholds) = strength.thresholds() else {
        return DustMask::new(width, height, Vec::new(), 0);
    };
    let radius = median_radius(width.max(height));

    let mut contrast = log_luminance(image);
    let scale = LogScale::of(&contrast);
    let levels: Vec<u16> = contrast.par_iter().map(|&v| scale.level(v)).collect();
    let background: Vec<f32> = separable_median(&levels, width, height, radius)
        .into_par_iter()
        .map(|level| scale.value(level))
        .collect();
    // The luminance is not needed again, so its buffer takes the contrast.
    contrast
        .par_iter_mut()
        .zip(&background)
        .for_each(|(value, median)| *value = median - *value);

    let noise = NoiseMap::estimate(width, height, &contrast);
    let rows: Vec<Vec<MarkedRun>> = (0..height)
        .into_par_iter()
        .map(|y| {
            marked_runs(y, width, |x| {
                let value = contrast[y * width + x];
                (value > thresholds.noise_multiple * noise.at(x, y)).then_some(value)
            })
        })
        .collect();

    // Larger components can pass no shape test, so they skip the filter.
    let max_area = thresholds.filter.max_area_factor() * (radius * radius) as f32;
    let candidates: Vec<DustCandidate> = connected_components(&rows)
        .into_iter()
        .filter(|component| component.area as f32 <= max_area)
        .map(|component| DustCandidate {
            id: 0,
            runs: component.runs,
            area: component.area,
            bounding_box: component.bounding_box,
            contrast: component.peak,
        })
        .collect();
    let candidate_count = candidates.len();

    let maps = ScanMaps {
        width,
        height,
        radius,
        background: &background,
        contrast: &contrast,
    };
    let mut spots: Vec<DustCandidate> = candidates
        .into_par_iter()
        .filter(|candidate| thresholds.filter.keeps(candidate, &maps))
        .collect();
    for (id, spot) in spots.iter_mut().enumerate() {
        spot.id = id;
    }
    tracing::debug!(
        ?strength,
        radius,
        candidate_count,
        spot_count = spots.len(),
        "dust detection"
    );
    DustMask::new(width, height, spots, mask_margin(radius))
}

/// Margin in pixels around the spots in the mask: 2 px at the reference
/// size, 1 px for small images.
fn mask_margin(radius: usize) -> u32 {
    (radius as f32 / 5.0).round().clamp(1.0, 2.0) as u32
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
    fn estimate(width: usize, height: usize, contrast: &[f32]) -> Self {
        let columns = width.div_ceil(NOISE_TILE);
        let rows = height.div_ceil(NOISE_TILE);
        let sigmas = (0..columns * rows)
            .into_par_iter()
            .map(|tile| {
                let (left, top) = ((tile % columns) * NOISE_TILE, (tile / columns) * NOISE_TILE);
                let mut deviations: Vec<f32> = (top..(top + NOISE_TILE).min(height))
                    .flat_map(|y| {
                        (left..(left + NOISE_TILE).min(width))
                            .map(move |x| contrast[y * width + x].abs())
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
