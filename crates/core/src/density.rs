//! Optical density of a negative, the roll density histogram, and the
//! normalization between the channel end points.

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::channels::EndPoints;
use crate::film_base::FilmBase;
use crate::image::{CHANNELS, LinearImage};

/// Smallest transmission (value / base). It avoids `log10(0)` and limits
/// the density of black pixels to 6.
pub const MIN_TRANSMISSION: f32 = 1e-6;

/// Lower limit of the histogram. Densities below the film base are noise
/// or a wrong base sample. A slide histogram holds `log10` of linear values,
/// which go down to `log10` of [`MIN_TRANSMISSION`].
const HISTOGRAM_MIN: f32 = -6.0;

/// Upper limit of the histogram: the density at [`MIN_TRANSMISSION`].
const HISTOGRAM_MAX: f32 = 6.0;

/// Number of histogram bins: one bin for each 0.001 of density.
const HISTOGRAM_BINS: usize = 12000;

const BIN_WIDTH: f32 = (HISTOGRAM_MAX - HISTOGRAM_MIN) / HISTOGRAM_BINS as f32;

/// Smallest span of a density range, to prevent a division by zero.
const MIN_SPAN: f32 = 1e-6;

/// Error of the density statistics.
#[derive(Debug, PartialEq, thiserror::Error)]
pub enum DensityError {
    #[error("end point percentiles {low} and {high} must be in 0..=1 with low < high")]
    InvalidPercentiles { low: f64, high: f64 },

    #[error("the density histogram has no values")]
    EmptyHistogram,
}

/// Density range of one channel, from the start to the end point.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct DensityRange {
    pub start: f32,
    pub end: f32,
}

impl DensityRange {
    /// Makes a range from its start and end densities.
    pub fn new(start: f32, end: f32) -> Self {
        Self { start, end }
    }

    /// Maps `density` linearly so that the start is 0.0 and the end is 1.0.
    /// Values outside the range are not clamped.
    pub fn normalize(&self, density: f32) -> f32 {
        (density - self.start) / self.span()
    }

    /// The divisor of [`Self::normalize`]: the span from the start to the
    /// end, at least a small positive value.
    pub fn span(&self) -> f32 {
        (self.end - self.start).max(MIN_SPAN)
    }
}

/// Percentiles (0.0–1.0) of the roll histogram that give the channel end points.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct EndPointPercentiles {
    pub low: f64,
    pub high: f64,
}

impl Default for EndPointPercentiles {
    fn default() -> Self {
        Self {
            low: 0.001,
            high: 0.998,
        }
    }
}

/// Converts a negative to per-channel density: `-log10(value / base)`.
pub fn density(image: &LinearImage, base: &FilmBase) -> LinearImage {
    let base = base.channels();
    image.map_channels(|c, value| -(value / base[c]).max(MIN_TRANSMISSION).log10())
}

/// Normalizes each density channel between its end points. The result is
/// not clamped, so the tone curve gets the values outside 0.0–1.0 too.
pub fn normalize(density: &LinearImage, ranges: &EndPoints) -> LinearImage {
    let ranges = ranges.channels();
    density.map_channels(|c, value| ranges[c].normalize(value))
}

/// Per-channel density histogram of the full roll or of one frame.
///
/// The bins are fixed, so the memory does not depend on the number of
/// frames, and the counts do not depend on the frame order.
#[derive(Clone, Debug, PartialEq)]
pub struct DensityHistogram {
    counts: Vec<[u64; CHANNELS]>,
}

impl Default for DensityHistogram {
    fn default() -> Self {
        Self {
            counts: empty_counts(),
        }
    }
}

impl DensityHistogram {
    /// Adds all pixels of a density image (one frame, inside its crop).
    /// Values outside the histogram range go to the first or last bin;
    /// NaN values are ignored.
    pub fn add(&mut self, density: &LinearImage) {
        let frame = density
            .par_rows()
            .fold(empty_counts, |mut counts, row| {
                for pixel in row.as_chunks::<CHANNELS>().0 {
                    for (channel, value) in pixel.iter().enumerate() {
                        if let Some(bin) = bin_index(*value) {
                            counts[bin][channel] += 1;
                        }
                    }
                }
                counts
            })
            .reduce(empty_counts, add_counts);
        self.counts = add_counts(std::mem::take(&mut self.counts), frame);
    }

    /// Returns the density at `percentile` (0.0–1.0) of `channel`, with
    /// linear interpolation inside the bin, or `None` if the channel is
    /// empty.
    pub fn percentile(&self, channel: usize, percentile: f64) -> Option<f32> {
        let total: u64 = self.counts.iter().map(|bin| bin[channel]).sum();
        if total == 0 {
            return None;
        }
        let rank = percentile * total as f64;
        let mut below = 0;
        for (index, bin) in self.counts.iter().enumerate() {
            let count = bin[channel];
            if count > 0 && (below + count) as f64 >= rank {
                let inside = ((rank - below as f64) / count as f64).clamp(0.0, 1.0);
                let fraction = (index as f64 + inside) / HISTOGRAM_BINS as f64;
                return Some(
                    HISTOGRAM_MIN + (fraction * f64::from(HISTOGRAM_MAX - HISTOGRAM_MIN)) as f32,
                );
            }
            below += count;
        }
        Some(HISTOGRAM_MAX)
    }

    /// Adds the counts into `bins` equal bins from density `min` to `max`,
    /// for display. Counts outside the interval are not included.
    pub fn resample(&self, min: f32, max: f32, bins: usize) -> Vec<[u64; CHANNELS]> {
        let mut resampled = vec![[0; CHANNELS]; bins];
        let width = (max - min) / bins as f32;
        if bins == 0 || width <= 0.0 {
            return resampled;
        }
        for (index, counts) in self.counts.iter().enumerate() {
            let center = HISTOGRAM_MIN + (index as f32 + 0.5) * BIN_WIDTH;
            let position = (center - min) / width;
            if !(0.0..bins as f32).contains(&position) {
                continue;
            }
            // The position is in 0..bins, so the cast cannot truncate.
            let target = &mut resampled[(position as usize).min(bins - 1)];
            for (total, count) in target.iter_mut().zip(counts) {
                *total += count;
            }
        }
        resampled
    }

    /// Returns the start and end density of each channel at the given
    /// percentiles.
    ///
    /// # Errors
    ///
    /// Returns an error if the percentiles are not valid or if the
    /// histogram is empty.
    pub fn end_points(
        &self,
        percentiles: EndPointPercentiles,
    ) -> Result<[DensityRange; CHANNELS], DensityError> {
        let EndPointPercentiles { low, high } = percentiles;
        if !(0.0..=1.0).contains(&low) || !(0.0..=1.0).contains(&high) || low >= high {
            return Err(DensityError::InvalidPercentiles { low, high });
        }
        let mut ranges = [DensityRange::new(0.0, 0.0); CHANNELS];
        for (channel, range) in ranges.iter_mut().enumerate() {
            let at = |p| {
                self.percentile(channel, p)
                    .ok_or(DensityError::EmptyHistogram)
            };
            *range = DensityRange::new(at(low)?, at(high)?);
        }
        Ok(ranges)
    }
}

fn empty_counts() -> Vec<[u64; CHANNELS]> {
    vec![[0; CHANNELS]; HISTOGRAM_BINS]
}

fn add_counts(
    mut total: Vec<[u64; CHANNELS]>,
    other: Vec<[u64; CHANNELS]>,
) -> Vec<[u64; CHANNELS]> {
    for (bin, other_bin) in total.iter_mut().zip(other) {
        for (count, other_count) in bin.iter_mut().zip(other_bin) {
            *count += other_count;
        }
    }
    total
}

fn bin_index(density: f32) -> Option<usize> {
    if density.is_nan() {
        return None;
    }
    // The float-to-integer cast saturates, so negative positions become 0.
    let position = ((density - HISTOGRAM_MIN) / BIN_WIDTH) as usize;
    Some(position.min(HISTOGRAM_BINS - 1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::film_base::{DEFAULT_BASE_PERCENTILE, frame_sample_percentile};
    use crate::test_utils::{gradient_positive, synthetic_negative};

    fn ranges() -> [DensityRange; CHANNELS] {
        [
            DensityRange::new(0.1, 1.9),
            DensityRange::new(0.15, 2.1),
            DensityRange::new(0.2, 2.5),
        ]
    }

    fn base() -> FilmBase {
        FilmBase::try_new([0.8, 0.5, 0.3]).unwrap()
    }

    /// Positive whose values are scaled by `exposure`, so frames differ.
    fn frame(exposure: f32) -> LinearImage {
        gradient_positive(60, 40).map_channels(|_, value| value * exposure)
    }

    #[test]
    fn density_and_normalize_invert_the_synthetic_negative() {
        let positive = frame(1.0);
        let negative = synthetic_negative(&positive, &base(), &ranges());

        let restored = normalize(&density(&negative, &base()), &EndPoints::Rgb(ranges()));

        for (value, expected) in restored.rows().flatten().zip(positive.rows().flatten()) {
            assert!((value - expected).abs() < 1e-4, "{value} vs {expected}");
        }
    }

    #[test]
    fn neutral_gray_stays_neutral_on_the_roll() {
        let negatives: Vec<LinearImage> = [0.7, 1.0, 0.9]
            .map(|exposure| synthetic_negative(&frame(exposure), &base(), &ranges()))
            .into();
        let samples: Vec<_> = negatives
            .iter()
            .map(|negative| frame_sample_percentile(negative, DEFAULT_BASE_PERCENTILE))
            .collect();
        let estimated_base = FilmBase::from_frame_samples(&samples).unwrap();
        let densities: Vec<LinearImage> = negatives
            .iter()
            .map(|negative| density(negative, &estimated_base))
            .collect();
        let mut histogram = DensityHistogram::default();
        densities.iter().for_each(|frame| histogram.add(frame));
        let end_points = histogram
            .end_points(EndPointPercentiles::default())
            .unwrap();

        let normalized = normalize(&densities[1], &EndPoints::Rgb(end_points));

        // Mid gray of the gradient.
        let gray = normalized.pixel(35, 20).unwrap();
        assert!(gray[0] > 0.2 && gray[0] < 0.8, "{gray:?}");
        for value in gray {
            assert!((value / gray[0] - 1.0).abs() < 0.01, "{gray:?}");
        }
    }

    #[test]
    fn histogram_does_not_depend_on_frame_order() {
        let frames: Vec<LinearImage> = [0.5, 1.0, 0.8]
            .map(|exposure| {
                density(
                    &synthetic_negative(&frame(exposure), &base(), &ranges()),
                    &base(),
                )
            })
            .into();
        let mut forward = DensityHistogram::default();
        frames.iter().for_each(|frame| forward.add(frame));
        let mut backward = DensityHistogram::default();
        frames.iter().rev().for_each(|frame| backward.add(frame));

        assert_eq!(forward, backward);
        assert_eq!(forward.counts.len(), HISTOGRAM_BINS);
        assert_eq!(
            forward.end_points(EndPointPercentiles::default()),
            backward.end_points(EndPointPercentiles::default())
        );
    }

    #[test]
    fn percentile_interpolates_and_clamps_out_of_range_values() {
        let data = [-9.0, 0.5, 9.0, f32::NAN]
            .into_iter()
            .flat_map(|value| [value; CHANNELS])
            .collect();
        let mut histogram = DensityHistogram::default();
        histogram.add(&LinearImage::try_new(4, 1, data).unwrap());

        assert_eq!(histogram.percentile(0, 0.0), Some(HISTOGRAM_MIN));
        let middle = histogram.percentile(0, 0.5).unwrap();
        assert!((middle - 0.5).abs() <= BIN_WIDTH, "{middle}");
        assert_eq!(histogram.percentile(0, 1.0), Some(HISTOGRAM_MAX));
    }

    #[test]
    fn resample_groups_the_bins_and_skips_values_outside() {
        let data = [0.05, 0.15, 0.16, 0.95, 2.0]
            .into_iter()
            .flat_map(|value| [value; CHANNELS])
            .collect();
        let mut histogram = DensityHistogram::default();
        histogram.add(&LinearImage::try_new(5, 1, data).unwrap());

        let bins = histogram.resample(0.0, 1.0, 10);

        let red: Vec<u64> = bins.iter().map(|bin| bin[0]).collect();
        assert_eq!(red, [1, 2, 0, 0, 0, 0, 0, 0, 0, 1]);
        assert!(
            histogram
                .resample(1.0, 1.0, 10)
                .iter()
                .all(|bin| *bin == [0; 3])
        );
    }

    #[test]
    fn end_points_reject_bad_input() {
        let empty = DensityHistogram::default();
        assert_eq!(
            empty.end_points(EndPointPercentiles::default()),
            Err(DensityError::EmptyHistogram)
        );
        let reversed = EndPointPercentiles {
            low: 0.9,
            high: 0.1,
        };
        assert!(matches!(
            empty.end_points(reversed),
            Err(DensityError::InvalidPercentiles { .. })
        ));
    }

    #[test]
    fn normalize_keeps_values_outside_the_range() {
        let range = DensityRange::new(1.0, 2.0);
        assert_eq!(range.normalize(0.5), -0.5);
        assert_eq!(range.normalize(2.5), 1.5);
    }
}
