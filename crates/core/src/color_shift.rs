//! Measurement of the [`ColorShift`] of the scanning lens from the edges in
//! the scans of a roll.

use rayon::prelude::*;

use crate::density::MIN_TRANSMISSION;
use crate::image::{CHANNELS, LinearImage};
use crate::resample::ColorShift;

/// Side of a measured patch in pixels: large enough to have edges in more
/// than one direction, and small enough to have one shift.
const PATCH_SIZE: usize = 96;

/// Step between the used pixels of a patch. The 3 × 3 mean makes neighbor
/// pixels almost equal, so more pixels cost time and add little.
const SAMPLE_STEP: usize = 2;

/// Pixels around a patch that its samples read: one for the derivatives and
/// one for the 3 × 3 mean.
const PATCH_MARGIN: usize = 2;

/// Side of a patch with its margin.
const BLOCK_SIZE: usize = PATCH_SIZE + 2 * PATCH_MARGIN;

/// Part of each scan side that is not measured, at each end. The film holder
/// is there, and its edges are not in the film plane.
const BORDER: f32 = 0.1;

/// Smallest RMS of the radial green gradient (`log10` per pixel) of a usable
/// patch. Below it, the grain is stronger than the detail.
const MIN_GRADIENT_RMS: f64 = 0.01;

/// Smallest distance of a usable patch from the scan center, as a part of
/// the corner distance. Nearer patches move too little to measure.
const MIN_CENTER_DISTANCE: f32 = 0.15;

/// Smallest number of patches for a reliable median. A frame with little
/// detail gives 0 to 5 patches, so 8 such frames usually stay below it.
const MIN_PATCHES: usize = 30;

/// Largest shift of a real lens: about 11 px at the corner of a 26 MP scan.
const MAX_SHIFT: f32 = 0.003;

/// Smallest pivot of the fit, as a part of its diagonal value. Below it, a
/// term depends on the others and the fit has no single solution.
const MIN_RELATIVE_PIVOT: f64 = 1e-9;

/// Terms of the fit: constant, green value, radial gradient, Laplacian.
const TERMS: usize = 4;

/// Normal equations of the fit, with one right side for red and one for blue.
type NormalEquations = [[f64; TERMS + 2]; TERMS];

/// Measures the shift of red and blue in each usable patch of a full scan.
///
/// The film and the light give each channel its own gain and contrast, and
/// the lens can give it its own blur. So the fit in each patch is
/// `log C = a + b · log G + c · dG/dr + d · lap(G)`, where `G` in the last
/// two terms is `log G`. The shift in pixels is `c / b`. The Laplacian term
/// takes the difference in blur.
///
/// The patches come from the full scan, before a crop, because the shift is
/// relative to the scan center. An image without detail gives no patches.
pub fn measure_patch_shifts(image: &LinearImage) -> Vec<ColorShift> {
    let lefts = patch_starts(image.width());
    let tops = patch_starts(image.height());
    tops.par_iter()
        .flat_map(|&top| {
            lefts
                .par_iter()
                .filter_map(move |&left| Patch::new(image, left, top)?.shift())
        })
        .collect()
}

/// First pixels of the patches along a scan side of `length` pixels.
fn patch_starts(length: usize) -> Vec<usize> {
    let border = ((length as f32 * BORDER).ceil() as usize).max(PATCH_MARGIN);
    let end = length.saturating_sub(border);
    (border..end)
        .step_by(PATCH_SIZE)
        .filter(|start| start + PATCH_SIZE <= end)
        .collect()
}

/// The `log10` values of a patch with its margin.
struct Patch {
    /// Row-major values with `BLOCK_SIZE` pixels per row.
    logs: Vec<[f32; CHANNELS]>,
    /// Position of the first value of the block from the scan center.
    origin: (f32, f32),
    /// Distance of the patch center from the scan center, in pixels.
    center_distance: f32,
}

impl Patch {
    /// Reads the patch that starts at (`left`, `top`). Returns `None` if it
    /// is too near to the scan center.
    fn new(image: &LinearImage, left: usize, top: usize) -> Option<Self> {
        let (half_width, half_height) = (image.width() as f32 / 2.0, image.height() as f32 / 2.0);
        let (block_left, block_top) = (left - PATCH_MARGIN, top - PATCH_MARGIN);
        let origin = (
            block_left as f32 + 0.5 - half_width,
            block_top as f32 + 0.5 - half_height,
        );
        let to_center = (BLOCK_SIZE - 1) as f32 / 2.0;
        let center_distance = (origin.0 + to_center).hypot(origin.1 + to_center);
        if center_distance < MIN_CENTER_DISTANCE * half_width.hypot(half_height) {
            return None;
        }
        let row_values = image.width() * CHANNELS;
        let logs = (block_top..block_top + BLOCK_SIZE)
            .flat_map(|y| {
                let start = y * row_values + block_left * CHANNELS;
                let row = &image.data()[start..start + BLOCK_SIZE * CHANNELS];
                row.as_chunks::<CHANNELS>().0
            })
            .map(|pixel| pixel.map(|value| value.max(MIN_TRANSMISSION).log10()))
            .collect();
        Some(Self {
            logs,
            origin,
            center_distance,
        })
    }

    /// Mean of the 3 × 3 values around the block position (`x`, `y`),
    /// against the grain.
    fn mean(&self, channel: usize, x: usize, y: usize) -> f32 {
        let sum: f32 = (y - 1..=y + 1)
            .flat_map(|row| &self.logs[row * BLOCK_SIZE + x - 1..=row * BLOCK_SIZE + x + 1])
            .map(|pixel| pixel[channel])
            .sum();
        sum / 9.0
    }

    /// The terms of the fit at the block position (`x`, `y`), then the red
    /// and the blue value.
    fn sample(&self, x: usize, y: usize) -> [f64; TERMS + 2] {
        let green = self.mean(1, x, y);
        let (left, right) = (self.mean(1, x - 1, y), self.mean(1, x + 1, y));
        let (above, below) = (self.mean(1, x, y - 1), self.mean(1, x, y + 1));
        let (from_center_x, from_center_y) = (self.origin.0 + x as f32, self.origin.1 + y as f32);
        let radial_gradient = ((right - left) * from_center_x + (below - above) * from_center_y)
            / (2.0 * from_center_x.hypot(from_center_y));
        let laplacian = left + right + above + below - 4.0 * green;
        [
            1.0,
            green,
            radial_gradient,
            laplacian,
            self.mean(0, x, y),
            self.mean(2, x, y),
        ]
        .map(f64::from)
    }

    /// Fits red and blue to green. Returns `None` if the patch has too
    /// little detail, or if a channel does not follow green.
    fn shift(&self) -> Option<ColorShift> {
        let mut equations: NormalEquations = [[0.0; TERMS + 2]; TERMS];
        let positions = || (PATCH_MARGIN..PATCH_MARGIN + PATCH_SIZE).step_by(SAMPLE_STEP);
        for y in positions() {
            for x in positions() {
                let sample = self.sample(x, y);
                for (row, term) in equations.iter_mut().zip(sample) {
                    for (sum, value) in row.iter_mut().zip(sample) {
                        *sum += term * value;
                    }
                }
            }
        }
        // The constant term is 1, so its diagonal value is the sample count.
        let gradient_rms = (equations[2][2] / equations[0][0]).sqrt();
        if gradient_rms < MIN_GRADIENT_RMS {
            return None;
        }
        let [_, contrast, gradient, _] = solve(equations)?;
        let relative_shift = |channel: usize| {
            let shift = gradient[channel] / contrast[channel] / f64::from(self.center_distance);
            (contrast[channel] > 0.0 && shift.is_finite()).then_some(shift as f32)
        };
        Some(ColorShift {
            red: relative_shift(0)?,
            blue: relative_shift(1)?,
        })
    }
}

/// Solves the normal equations for both right sides with Gauss-Jordan
/// elimination. Their matrix is symmetric and positive, so no row exchange
/// is necessary. Returns `None` if the terms are not independent.
fn solve(mut equations: NormalEquations) -> Option<[[f64; 2]; TERMS]> {
    let diagonal: [f64; TERMS] = std::array::from_fn(|term| equations[term][term]);
    for term in 0..TERMS {
        let pivot = equations[term][term];
        if pivot <= MIN_RELATIVE_PIVOT * diagonal[term] {
            return None;
        }
        let pivot_row = equations[term].map(|value| value / pivot);
        equations[term] = pivot_row;
        for (index, row) in equations.iter_mut().enumerate() {
            if index != term {
                let factor = row[term];
                for (value, pivot_value) in row.iter_mut().zip(pivot_row) {
                    *value -= factor * pivot_value;
                }
            }
        }
    }
    Some(equations.map(|row| [row[TERMS], row[TERMS + 1]]))
}

/// Distribution of the shift of one channel over the patches of a roll.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Quartiles {
    pub lower: f32,
    pub median: f32,
    pub upper: f32,
}

impl Quartiles {
    /// Quartiles of `values`, or zero without values.
    fn of(mut values: Vec<f32>) -> Self {
        if values.is_empty() {
            return Self::default();
        }
        values.sort_unstable_by(f32::total_cmp);
        let at = |quarter: usize| values[(values.len() * quarter / 4).min(values.len() - 1)];
        Self {
            lower: at(1),
            median: at(2),
            upper: at(3),
        }
    }
}

/// The patch shifts of all measured frames of a roll.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShiftStatistics {
    /// Number of usable patches.
    pub patches: usize,
    pub red: Quartiles,
    pub blue: Quartiles,
}

impl ShiftStatistics {
    /// Statistics of the patches of all frames together, so a frame with
    /// little detail has little weight.
    pub fn new(patches: &[ColorShift]) -> Self {
        Self {
            patches: patches.len(),
            red: Quartiles::of(patches.iter().map(|shift| shift.red).collect()),
            blue: Quartiles::of(patches.iter().map(|shift| shift.blue).collect()),
        }
    }

    /// The shift of the roll: the median of each channel. It is zero for
    /// both channels if there are too few patches, or if a median is larger
    /// than a real lens gives.
    pub fn color_shift(&self) -> ColorShift {
        let (red, blue) = (self.red.median, self.blue.median);
        if self.patches < MIN_PATCHES || red.abs().max(blue.abs()) > MAX_SHIFT {
            return ColorShift::default();
        }
        ColorShift { red, blue }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_utils::{TextureChannel, textured_image};

    const SIZE: (usize, usize) = (1200, 800);
    const RED: f32 = -0.0015;
    const BLUE: f32 = 0.001;

    fn measure(channels: [TextureChannel; CHANNELS], noise: f32) -> ColorShift {
        let image = textured_image(SIZE.0, SIZE.1, &channels, noise);
        ShiftStatistics::new(&measure_patch_shifts(&image)).color_shift()
    }

    fn shifted(shift: f32) -> TextureChannel {
        TextureChannel {
            shift,
            ..TextureChannel::default()
        }
    }

    #[track_caller]
    fn assert_near(measured: ColorShift, tolerance: f32) {
        for (value, expected) in [(measured.red, RED), (measured.blue, BLUE)] {
            assert!(
                (value - expected).abs() <= tolerance * expected.abs(),
                "measured {value}, expected {expected}"
            );
        }
    }

    #[test]
    fn known_shift_is_measured() {
        let measured = measure([shifted(RED), shifted(0.0), shifted(BLUE)], 0.0);
        assert_near(measured, 0.1);
    }

    #[test]
    fn orange_mask_noise_and_blue_blur_do_not_change_the_shift() {
        let red = TextureChannel {
            gain: 0.8,
            contrast: 0.7,
            ..shifted(RED)
        };
        let blue = TextureChannel {
            gain: 0.1,
            contrast: 1.3,
            blur: 1.5,
            ..shifted(BLUE)
        };
        assert_near(measure([red, shifted(0.0), blue], 0.01), 0.2);
    }

    #[test]
    fn image_without_detail_gives_no_patch_and_zero_shift() {
        let flat = TextureChannel {
            contrast: 0.0,
            ..TextureChannel::default()
        };
        let image = textured_image(SIZE.0, SIZE.1, &[flat; CHANNELS], 0.01);
        let patches = measure_patch_shifts(&image);
        assert!(patches.is_empty(), "{} patches", patches.len());
        assert_eq!(
            ShiftStatistics::new(&patches).color_shift(),
            ColorShift::default()
        );
    }

    #[test]
    fn image_smaller_than_a_patch_gives_no_patch() {
        let image = LinearImage::try_new(1, 1, vec![0.5; CHANNELS]).unwrap();
        assert!(measure_patch_shifts(&image).is_empty());
    }

    #[test]
    fn shift_above_the_limit_gives_zero() {
        let too_large = MAX_SHIFT * 1.5;
        let channels = [shifted(too_large), shifted(0.0), shifted(BLUE)];
        let image = textured_image(SIZE.0, SIZE.1, &channels, 0.0);
        let statistics = ShiftStatistics::new(&measure_patch_shifts(&image));
        assert!(statistics.patches >= MIN_PATCHES);
        assert_eq!(statistics.color_shift(), ColorShift::default());
    }

    #[test]
    fn too_few_patches_give_zero() {
        let patch = ColorShift {
            red: RED,
            blue: BLUE,
        };
        let shift_of = |count| ShiftStatistics::new(&vec![patch; count]).color_shift();
        assert_eq!(shift_of(MIN_PATCHES - 1), ColorShift::default());
        assert_eq!(shift_of(MIN_PATCHES), patch);
    }
}
