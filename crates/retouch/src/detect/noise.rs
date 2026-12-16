//! Grain noise model: the noise of each channel as a function of the density.

use inverso_core::CHANNELS;
use rayon::iter::{IntoParallelRefIterator, ParallelIterator};

use super::density::Density;
use super::plane::Plane;

/// Converts the median absolute deviation of Gaussian noise to `σ`.
const MAD_TO_SIGMA: f32 = 1.4826;
/// The high-pass (pixel minus the 5 × 5 mean, the pixel included) keeps
/// 96% of the variance of white noise. This factor gives back `σ`.
const HIGH_PASS_GAIN: f32 = 1.020_620_7;
/// Radius of the box mean of the high-pass (5 × 5).
const BOX_RADIUS: usize = 2;
/// A block is flat when the mean squared gradient of its 5 × 5 mean is at
/// most this part of its high-pass variance. White noise alone gives about
/// 0.016. The limit lets a smooth gradient of about 0.3 `σ` per pixel pass
/// and stops blocks with an edge or with coarse texture.
const FLAT_GRADIENT_RATIO: f32 = 0.1;
/// The noise samples use every fourth pixel in x and y: a 24 MP frame then
/// still gives about a million samples, and the MAD stays fast.
const SAMPLE_STEP: usize = 4;
/// Fewest samples for the `σ` of one density bin: the MAD of 1000
/// samples is within about 4% of the true value.
const MIN_BIN_SAMPLES: usize = 1000;
/// Lowest `σ`, so a division by `σ` stays finite on synthetic noise-free data.
const MIN_SIGMA: f32 = 1e-6;

/// Pixel rectangle of a noise block: columns `left..right`, rows `top..bottom`.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub(crate) struct Block {
    pub left: usize,
    pub top: usize,
    pub right: usize,
    pub bottom: usize,
}

impl Block {
    /// Pixels of the block, every `step` pixels in x and y.
    pub(crate) fn pixels(self, step: usize) -> impl Iterator<Item = (usize, usize)> {
        (self.top..self.bottom)
            .step_by(step)
            .flat_map(move |y| (self.left..self.right).step_by(step).map(move |x| (x, y)))
    }
}

/// Grain noise `σ_c(D)` of each channel and `σ_w(D)` of the combined
/// density `D_w`, measured on the flat blocks of the frame.
///
/// All tables use the level of `D_w` as the density. The channel weights
/// of `D_w` need the channel noise, so they come first, from all flat
/// blocks together (one weight per channel). Then `D_w` exists and gives
/// the bins, so a lookup with a `D_w` background level is exact.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct NoiseModel {
    level_min: f32,
    level_step: f32,
    sigma_w: Vec<f32>,
    sigma_channels: [Vec<f32>; CHANNELS],
    weights: [f32; CHANNELS],
    flat_blocks: Vec<Block>,
}

impl NoiseModel {
    /// Measures the noise of `density` in blocks of `block_px` and gives
    /// the model with the combined density `D_w`, because the model needs
    /// `D_w` for its bins.
    pub(crate) fn estimate(density: &Density, block_px: usize, bins: usize) -> (Self, Plane) {
        let channels = density.channels();
        let mean = |x: usize, y: usize| channels.iter().map(|c| c.get(x, y)).sum::<f32>() / 3.0;
        let blocks = tile(density.width(), density.height(), block_px);
        let flat: Vec<Block> = blocks
            .par_iter()
            .copied()
            .filter(|&block| is_flat(&BlockWindow::new(block, mean)))
            .collect();
        // A frame without a flat block still needs a noise level.
        let flat_blocks = if flat.is_empty() { blocks } else { flat };

        let channel_samples: Vec<[Vec<f32>; CHANNELS]> = flat_blocks
            .par_iter()
            .map(|&block| {
                std::array::from_fn(|c| {
                    BlockWindow::new(block, |x, y| channels[c].get(x, y)).samples()
                })
            })
            .collect();
        let weights = inverse_variance_weights(&channel_samples);
        let d_w = density.weighted(weights);

        let (w_samples, levels): (Vec<Vec<f32>>, Vec<f32>) = flat_blocks
            .par_iter()
            .map(|&block| {
                let window = BlockWindow::new(block, |x, y| d_w.get(x, y));
                (window.samples(), window.mean())
            })
            .unzip();
        let bins = Bins::new(&levels, bins);
        let sigma_w = bins.sigma_table(&levels, |block| &w_samples[block]);
        let sigma_channels =
            std::array::from_fn(|c| bins.sigma_table(&levels, |block| &channel_samples[block][c]));
        let model = Self {
            level_min: bins.min,
            level_step: bins.step,
            sigma_w,
            sigma_channels,
            weights,
            flat_blocks,
        };
        (model, d_w)
    }

    /// Noise `σ_w` of `D_w` at the density level `level`.
    pub(crate) fn sigma_w(&self, level: f32) -> f32 {
        self.lookup(&self.sigma_w, level)
    }

    /// Noise `σ_c` of `channel` at the `D_w` level `level`.
    #[cfg(test)]
    pub(crate) fn sigma_channel(&self, channel: usize, level: f32) -> f32 {
        self.lookup(&self.sigma_channels[channel], level)
    }

    /// Weights of the channels in `D_w`: the inverse of the channel noise
    /// variance, normalized to a sum of 1.
    #[cfg(test)]
    pub(crate) fn weights(&self) -> [f32; CHANNELS] {
        self.weights
    }

    /// Blocks that the model used: grain without image detail.
    pub(crate) fn flat_blocks(&self) -> &[Block] {
        &self.flat_blocks
    }

    /// Linear interpolation between the bin centers, constant past the ends.
    /// A model without samples gives an infinite `σ`, so nothing is a defect.
    fn lookup(&self, table: &[f32], level: f32) -> f32 {
        let Some(&last) = table.last() else {
            return f32::INFINITY;
        };
        let position = ((level - self.level_min) / self.level_step - 0.5).max(0.0);
        let index = position.floor() as usize;
        if index + 1 >= table.len() {
            return last;
        }
        let fraction = position - index as f32;
        table[index] + (table[index + 1] - table[index]) * fraction
    }
}

/// Density bins over the range of the block levels.
struct Bins {
    min: f32,
    step: f32,
    count: usize,
}

impl Bins {
    fn new(levels: &[f32], count: usize) -> Self {
        let min = levels.iter().copied().fold(f32::INFINITY, f32::min);
        let max = levels.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        let step = (max - min) / count as f32;
        let (min, step) = if step.is_finite() && step > 0.0 {
            (min, step)
        } else {
            // One level (or none): all blocks go into the first bin.
            (if min.is_finite() { min } else { 0.0 }, 1.0)
        };
        Self { min, step, count }
    }

    fn index(&self, level: f32) -> usize {
        (((level - self.min) / self.step) as usize).min(self.count - 1)
    }

    /// `σ` of each bin from the samples of its blocks. Bins with too few
    /// samples get a linear interpolation, then a [1, 2, 1] smoothing
    /// removes steps. If no bin has enough samples, all samples together
    /// give one `σ`. No samples at all give an empty table.
    fn sigma_table<'a>(&self, levels: &[f32], samples: impl Fn(usize) -> &'a [f32]) -> Vec<f32> {
        let mut pooled = vec![Vec::new(); self.count];
        for (block, &level) in levels.iter().enumerate() {
            pooled[self.index(level)].extend_from_slice(samples(block));
        }
        let sigma = |values: &mut [f32]| {
            robust_sigma(values).map(|sigma| (sigma * HIGH_PASS_GAIN).max(MIN_SIGMA))
        };
        let sigmas: Vec<Option<f32>> = pooled
            .iter_mut()
            .map(|values| {
                if values.len() >= MIN_BIN_SAMPLES {
                    sigma(values)
                } else {
                    None
                }
            })
            .collect();
        if sigmas.iter().all(Option::is_none) {
            let mut all: Vec<f32> = pooled.concat();
            return sigma(&mut all).map_or_else(Vec::new, |sigma| vec![sigma; self.count]);
        }
        smooth(&fill_empty(&sigmas))
    }
}

/// Pixels of one block, with a summed-area table for fast box means.
struct BlockWindow {
    width: usize,
    height: usize,
    values: Vec<f32>,
    sums: Vec<f64>,
}

impl BlockWindow {
    fn new(block: Block, value: impl Fn(usize, usize) -> f32) -> Self {
        let width = block.right - block.left;
        let height = block.bottom - block.top;
        let mut values = Vec::with_capacity(width * height);
        let mut sums = vec![0.0; (width + 1) * (height + 1)];
        for y in 0..height {
            let mut row_sum = 0.0;
            for x in 0..width {
                let v = value(block.left + x, block.top + y);
                values.push(v);
                row_sum += f64::from(v);
                sums[(y + 1) * (width + 1) + x + 1] = sums[y * (width + 1) + x + 1] + row_sum;
            }
        }
        Self {
            width,
            height,
            values,
            sums,
        }
    }

    /// Mean of all pixels.
    fn mean(&self) -> f32 {
        (self.sums[self.sums.len() - 1] / self.values.len() as f64) as f32
    }

    /// 5 × 5 mean around a pixel at least `BOX_RADIUS` from the edges.
    fn box_mean(&self, x: usize, y: usize) -> f32 {
        let stride = self.width + 1;
        let (x0, y0, x1, y1) = (
            x - BOX_RADIUS,
            y - BOX_RADIUS,
            x + BOX_RADIUS + 1,
            y + BOX_RADIUS + 1,
        );
        let sum =
            self.sums[y1 * stride + x1] - self.sums[y0 * stride + x1] - self.sums[y1 * stride + x0]
                + self.sums[y0 * stride + x0];
        (sum / ((2 * BOX_RADIUS + 1) * (2 * BOX_RADIUS + 1)) as f64) as f32
    }

    fn high_pass(&self, x: usize, y: usize) -> f32 {
        self.values[y * self.width + x] - self.box_mean(x, y)
    }

    /// Pixels where the box mean fits, every `step` pixels.
    fn inner(&self, step: usize) -> impl Iterator<Item = (usize, usize)> + '_ {
        let columns = BOX_RADIUS..self.width.saturating_sub(BOX_RADIUS);
        (BOX_RADIUS..self.height.saturating_sub(BOX_RADIUS))
            .step_by(step)
            .flat_map(move |y| columns.clone().step_by(step).map(move |x| (x, y)))
    }

    /// High-pass values of the noise samples.
    fn samples(&self) -> Vec<f32> {
        self.inner(SAMPLE_STEP)
            .map(|(x, y)| self.high_pass(x, y))
            .collect()
    }
}

/// Flat block rule: the background (the 5 × 5 mean) changes little
/// compared with the grain (the high-pass).
fn is_flat(window: &BlockWindow) -> bool {
    let mut high_pass: Vec<f32> = window
        .inner(1)
        .map(|(x, y)| window.high_pass(x, y))
        .collect();
    let Some(sigma) = robust_sigma(&mut high_pass) else {
        return false;
    };
    let margin = BOX_RADIUS + 1;
    let (mut energy, mut count) = (0.0, 0usize);
    for y in margin..window.height.saturating_sub(margin) {
        for x in margin..window.width.saturating_sub(margin) {
            let gx = (window.box_mean(x + 1, y) - window.box_mean(x - 1, y)) / 2.0;
            let gy = (window.box_mean(x, y + 1) - window.box_mean(x, y - 1)) / 2.0;
            energy += gx * gx + gy * gy;
            count += 1;
        }
    }
    count > 0 && energy / count as f32 <= FLAT_GRADIENT_RATIO * sigma * sigma
}

/// Splits the frame into whole blocks of `size`. A frame smaller than one
/// block is one block.
fn tile(width: usize, height: usize, size: usize) -> Vec<Block> {
    let (size_x, size_y) = (size.min(width), size.min(height));
    let mut blocks = Vec::new();
    for top in (0..=height - size_y).step_by(size_y) {
        for left in (0..=width - size_x).step_by(size_x) {
            blocks.push(Block {
                left,
                top,
                right: left + size_x,
                bottom: top + size_y,
            });
        }
    }
    blocks
}

/// Channel weights proportional to `1 / σ_c²`, from the samples of all blocks.
fn inverse_variance_weights(samples: &[[Vec<f32>; CHANNELS]]) -> [f32; CHANNELS] {
    let inverse: [f32; CHANNELS] = std::array::from_fn(|c| {
        let mut pooled: Vec<f32> = samples
            .iter()
            .flat_map(|block| block[c].iter().copied())
            .collect();
        robust_sigma(&mut pooled).map_or(1.0, |sigma| sigma.max(MIN_SIGMA).powi(-2))
    });
    let total: f32 = inverse.iter().sum();
    inverse.map(|value| value / total)
}

/// `σ = 1.4826 × MAD`, or `None` without values. Reorders `values`.
pub(crate) fn robust_sigma(values: &mut [f32]) -> Option<f32> {
    let median = median_of(values)?;
    for value in values.iter_mut() {
        *value = (*value - median).abs();
    }
    median_of(values).map(|mad| MAD_TO_SIGMA * mad)
}

/// Middle value (the upper one of an even count). Reorders `values`.
pub(crate) fn median_of(values: &mut [f32]) -> Option<f32> {
    if values.is_empty() {
        return None;
    }
    let middle = values.len() / 2;
    let (_, value, _) = values.select_nth_unstable_by(middle, f32::total_cmp);
    Some(*value)
}

/// Value at the fraction `q` (0 to 1) of the sorted values, or `None`
/// without values. Reorders `values`.
pub(crate) fn percentile_of(values: &mut [f32], q: f32) -> Option<f32> {
    if values.is_empty() {
        return None;
    }
    let index = ((values.len() - 1) as f32 * q.clamp(0.0, 1.0)).round() as usize;
    let (_, value, _) = values.select_nth_unstable_by(index, f32::total_cmp);
    Some(*value)
}

/// Gives each empty bin the linear interpolation of its filled neighbors;
/// bins before the first or after the last filled bin copy it.
fn fill_empty(bins: &[Option<f32>]) -> Vec<f32> {
    let filled: Vec<(usize, f32)> = bins
        .iter()
        .enumerate()
        .filter_map(|(index, value)| value.map(|value| (index, value)))
        .collect();
    let (Some(&first), Some(&last)) = (filled.first(), filled.last()) else {
        return Vec::new();
    };
    (0..bins.len())
        .map(|index| {
            if index <= first.0 {
                return first.1;
            }
            if index >= last.0 {
                return last.1;
            }
            let after = filled.partition_point(|&(filled_index, _)| filled_index < index);
            let (low, high) = (filled[after - 1], filled[after]);
            let fraction = (index - low.0) as f32 / (high.0 - low.0) as f32;
            low.1 + (high.1 - low.1) * fraction
        })
        .collect()
}

/// [1, 2, 1] / 4 smoothing; the end bins use themselves as the outer neighbor.
fn smooth(table: &[f32]) -> Vec<f32> {
    (0..table.len())
        .map(|index| {
            let before = table[index.saturating_sub(1)];
            let after = table[(index + 1).min(table.len() - 1)];
            (before + 2.0 * table[index] + after) / 4.0
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use inverso_core::FilmBase;

    use super::super::test_support::{Random, negative};
    use super::*;

    const SIGMAS: [f32; CHANNELS] = [0.01, 0.02, 0.04];

    fn noisy_density(width: usize, height: usize, level: impl Fn(usize, usize) -> f32) -> Density {
        let base = FilmBase::try_new([0.8, 0.5, 0.3]).unwrap();
        let mut random = Random::new(3);
        let image = negative(width, height, &base, |x, y, c| {
            level(x, y) + 0.1 * c as f32 + SIGMAS[c] * random.gaussian()
        });
        Density::new(&image, &base)
    }

    fn assert_close(actual: f32, expected: f32, what: &str) {
        let error = (actual / expected - 1.0).abs();
        assert!(error < 0.05, "{what}: σ {actual}, expected {expected}");
    }

    #[test]
    fn flat_frame_gives_the_known_noise_of_each_channel() {
        let density = noisy_density(512, 512, |_, _| 0.6);
        let (model, d_w) = NoiseModel::estimate(&density, 32, 16);
        let level = d_w.get(100, 100);
        for (c, &sigma) in SIGMAS.iter().enumerate() {
            assert_close(
                model.sigma_channel(c, level),
                sigma,
                &format!("channel {c}"),
            );
        }
        let expected_w = 1.0 / SIGMAS.iter().map(|s| s.powi(-2)).sum::<f32>().sqrt();
        assert_close(model.sigma_w(level), expected_w, "D_w");
    }

    #[test]
    fn blocks_with_an_edge_do_not_change_the_noise() {
        // Strong vertical edges every 48 px: most blocks hold an edge.
        let density = noisy_density(512, 512, |x, _| if (x / 48) % 2 == 0 { 0.4 } else { 1.4 });
        let (model, _) = NoiseModel::estimate(&density, 32, 16);
        for (c, &sigma) in SIGMAS.iter().enumerate() {
            assert_close(
                model.sigma_channel(c, 0.5),
                sigma,
                &format!("channel {c} low"),
            );
            assert_close(
                model.sigma_channel(c, 1.5),
                sigma,
                &format!("channel {c} high"),
            );
        }
    }

    #[test]
    fn weights_follow_the_inverse_noise_variance() {
        let density = noisy_density(256, 256, |_, _| 0.6);
        let (model, _) = NoiseModel::estimate(&density, 32, 16);
        let [red, green, blue] = model.weights();
        assert!(
            (red / green - 4.0).abs() < 0.4,
            "red / green {}",
            red / green
        );
        assert!(
            (green / blue - 4.0).abs() < 0.4,
            "green / blue {}",
            green / blue
        );
    }

    #[test]
    fn empty_bins_get_interpolated_values() {
        assert_eq!(
            fill_empty(&[None, Some(1.0), None, None, Some(4.0), None]),
            vec![1.0, 1.0, 2.0, 3.0, 4.0, 4.0]
        );
    }
}
