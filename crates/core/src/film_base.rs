//! Film base: the value of the unexposed film, one value for the full roll.

use serde::{Deserialize, Serialize};

use crate::channels::PerChannel;
use crate::image::{CHANNELS, LinearImage};
use crate::resample::{NormRect, crop_rotate};

/// Default per-channel percentile of a frame when the user gives no base
/// rectangle. The film base is the brightest area of a negative; a value
/// below 1.0 ignores hot pixels and holes in the film.
pub const DEFAULT_BASE_PERCENTILE: f64 = 0.995;

/// A frame is an outlier when a channel is farther than this many robust
/// standard deviations from the roll median.
const OUTLIER_SIGMAS: f32 = 3.0;

/// Converts the median absolute deviation to a standard deviation for
/// normally distributed values.
const MAD_TO_SIGMA: f32 = 1.4826;

/// Smallest outlier tolerance, relative to the median. Without it, a roll
/// of nearly equal frames has a MAD near zero and loses good frames.
const MIN_RELATIVE_TOLERANCE: f32 = 1e-3;

/// Largest density difference in one channel between a manual film base and
/// the automatic one before the app shows a warning. Film base samples of
/// one roll are much nearer than this; an image area is usually farther.
pub const FAR_BASE_DENSITY: f32 = 0.15;

/// Error of the film base estimate.
#[derive(Debug, PartialEq, thiserror::Error)]
pub enum FilmBaseError {
    #[error("no frame samples for the film base")]
    NoSamples,

    #[error("film base channel {channel} is {value}, but it must be positive")]
    NotPositive { channel: usize, value: f32 },
}

/// Linear camera value of the unexposed film: one value per RGB channel for
/// a color film, one gray value for a B&W film. All values are positive.
///
/// It is stored as a plain `[r, g, b]` array or a plain number.
/// Deserialization checks the values, because a project file can contain
/// any value.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "PerChannel<f32>", into = "PerChannel<f32>")]
pub struct FilmBase {
    values: PerChannel<f32>,
}

impl FilmBase {
    /// Makes the film base of a color film.
    ///
    /// # Errors
    ///
    /// Returns an error if a channel is not a positive finite number,
    /// because the density divides by it.
    pub fn try_new(rgb: [f32; CHANNELS]) -> Result<Self, FilmBaseError> {
        Self::try_from(PerChannel::Rgb(rgb))
    }

    /// Makes the film base of a B&W film.
    ///
    /// # Errors
    ///
    /// Returns an error if `value` is not a positive finite number.
    pub fn try_gray(value: f32) -> Result<Self, FilmBaseError> {
        Self::try_from(PerChannel::Gray(value))
    }

    /// Estimates the roll film base from one sample per frame.
    ///
    /// The estimate is the per-channel median of the samples, without the
    /// outlier frames. A frame is an outlier when one of its channels is
    /// outside the median ± 3 robust standard deviations (from the MAD).
    /// The source of the samples does not matter: see
    /// [`frame_sample_in_rect`] and [`frame_sample_percentile`].
    ///
    /// # Errors
    ///
    /// Returns an error if `samples` is empty or if the result is not
    /// positive.
    pub fn from_frame_samples(samples: &[[f32; CHANNELS]]) -> Result<Self, FilmBaseError> {
        let median = channel_medians(samples).ok_or(FilmBaseError::NoSamples)?;
        let deviations: Vec<[f32; CHANNELS]> = samples
            .iter()
            .map(|sample| std::array::from_fn(|c| (sample[c] - median[c]).abs()))
            .collect();
        let mad = channel_medians(&deviations).ok_or(FilmBaseError::NoSamples)?;
        let tolerance: [f32; CHANNELS] = std::array::from_fn(|c| {
            (OUTLIER_SIGMAS * MAD_TO_SIGMA * mad[c]).max(MIN_RELATIVE_TOLERANCE * median[c].abs())
        });
        let inliers: Vec<[f32; CHANNELS]> = samples
            .iter()
            .filter(|sample| (0..CHANNELS).all(|c| (sample[c] - median[c]).abs() <= tolerance[c]))
            .copied()
            .collect();
        Self::try_new(channel_medians(&inliers).unwrap_or(median))
    }

    /// Film base of a scan that got `gain` times the light. `gain` must be
    /// a positive finite number.
    pub fn scaled(self, gain: f32) -> Self {
        debug_assert!(gain.is_finite() && gain > 0.0, "gain {gain}");
        Self {
            values: self.values.map(|value| value * gain),
        }
    }

    /// The stored values: RGB or gray.
    pub fn values(&self) -> PerChannel<f32> {
        self.values
    }

    /// The value for each of the three image channels; see
    /// [`PerChannel::channels`].
    pub fn channels(&self) -> [f32; CHANNELS] {
        self.values.channels()
    }

    /// Returns `true` for the film base of a B&W film.
    pub fn is_gray(&self) -> bool {
        self.values.is_gray()
    }

    /// Returns `true` if a channel of `other` differs from this base by
    /// more than [`FAR_BASE_DENSITY`]. Then a manual sample probably
    /// contains image content and not only film base.
    pub fn is_far_from(&self, other: &Self) -> bool {
        self.channels()
            .iter()
            .zip(other.channels())
            .any(|(a, b)| (a / b).log10().abs() > FAR_BASE_DENSITY)
    }
}

impl TryFrom<PerChannel<f32>> for FilmBase {
    type Error = FilmBaseError;

    fn try_from(values: PerChannel<f32>) -> Result<Self, Self::Error> {
        let channels = values.channels();
        match channels
            .iter()
            .position(|value| !(value.is_finite() && *value > 0.0))
        {
            Some(channel) => Err(FilmBaseError::NotPositive {
                channel,
                value: channels[channel],
            }),
            None => Ok(Self { values }),
        }
    }
}

impl From<FilmBase> for PerChannel<f32> {
    fn from(base: FilmBase) -> Self {
        base.values
    }
}

/// Film base sample of one frame: the per-channel median of the pixels in
/// `rect`, a normalized rectangle that contains only film base.
pub fn frame_sample_in_rect(image: &LinearImage, rect: NormRect) -> [f32; CHANNELS] {
    crop_rotate(image, rect, 0.0).channel_percentiles(0.5)
}

/// Film base sample of one frame without a base rectangle: the per-channel
/// value at `percentile` (0.0–1.0), usually [`DEFAULT_BASE_PERCENTILE`].
pub fn frame_sample_percentile(image: &LinearImage, percentile: f64) -> [f32; CHANNELS] {
    image.channel_percentiles(percentile)
}

/// Per-channel median, or `None` if there are no samples.
fn channel_medians(samples: &[[f32; CHANNELS]]) -> Option<[f32; CHANNELS]> {
    if samples.is_empty() {
        return None;
    }
    Some(std::array::from_fn(|channel| {
        let mut values: Vec<f32> = samples.iter().map(|sample| sample[channel]).collect();
        values.sort_unstable_by(f32::total_cmp);
        let middle = values.len() / 2;
        if values.len().is_multiple_of(2) {
            (values[middle - 1] + values[middle]) / 2.0
        } else {
            values[middle]
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::density::DensityRange;
    use crate::test_utils::{gradient_positive, synthetic_negative};

    const TRUE_BASE: [f32; CHANNELS] = [0.8, 0.5, 0.3];

    fn ranges() -> [DensityRange; CHANNELS] {
        [
            DensityRange::new(0.0, 1.8),
            DensityRange::new(0.0, 2.0),
            DensityRange::new(0.0, 2.3),
        ]
    }

    fn assert_close(actual: [f32; CHANNELS], expected: [f32; CHANNELS], tolerance: f32) {
        for (a, e) in actual.iter().zip(expected) {
            assert!(
                (a / e - 1.0).abs() < tolerance,
                "{actual:?} vs {expected:?}"
            );
        }
    }

    #[test]
    fn percentile_estimate_ignores_outlier_frames() {
        let positive = gradient_positive(40, 30);
        let samples: Vec<[f32; CHANNELS]> = (0..20)
            .map(|frame| {
                // Every tenth frame has a wrong base, for example a light leak.
                let factor: [f32; CHANNELS] = if frame % 10 == 3 {
                    [1.4, 0.7, 1.2]
                } else {
                    [1.0 + 0.004 * (frame as f32).sin(); CHANNELS]
                };
                let base =
                    FilmBase::try_new(std::array::from_fn(|c| TRUE_BASE[c] * factor[c])).unwrap();
                let negative = synthetic_negative(&positive, &base, &ranges());
                frame_sample_percentile(&negative, DEFAULT_BASE_PERCENTILE)
            })
            .collect();

        let estimate = FilmBase::from_frame_samples(&samples).unwrap();

        assert_close(estimate.channels(), TRUE_BASE, 0.01);
    }

    #[test]
    fn rect_sample_reads_the_base_strip() {
        let base = FilmBase::try_new(TRUE_BASE).unwrap();
        let negative = synthetic_negative(&gradient_positive(40, 30), &base, &ranges());
        // The first columns of the gradient have no exposure.
        let strip = NormRect {
            x: 0.0,
            y: 0.0,
            width: 0.05,
            height: 1.0,
        };

        assert_close(frame_sample_in_rect(&negative, strip), TRUE_BASE, 0.01);
    }

    #[test]
    fn far_base_warning_needs_more_than_the_threshold_in_one_channel() {
        let base = FilmBase::try_new(TRUE_BASE).unwrap();
        // 10^0.1 is about 1.26: a 26% brighter red is still near.
        let near = FilmBase::try_new([TRUE_BASE[0] * 1.26, TRUE_BASE[1], TRUE_BASE[2]]).unwrap();
        // 10^0.15 is about 1.41: a blue at 70% is 0.155 density away.
        let far = FilmBase::try_new([TRUE_BASE[0], TRUE_BASE[1], TRUE_BASE[2] * 0.7]).unwrap();

        assert!(!base.is_far_from(&base));
        assert!(!base.is_far_from(&near));
        assert!(base.is_far_from(&far) && far.is_far_from(&base));
    }

    #[test]
    fn equal_samples_are_all_kept() {
        let estimate = FilmBase::from_frame_samples(&[TRUE_BASE; 4]).unwrap();
        assert_eq!(estimate.channels(), TRUE_BASE);
    }

    #[test]
    fn from_frame_samples_rejects_empty_list() {
        assert_eq!(
            FilmBase::from_frame_samples(&[]),
            Err(FilmBaseError::NoSamples)
        );
    }

    #[test]
    fn try_new_rejects_non_positive_channel() {
        assert_eq!(
            FilmBase::try_new([0.5, 0.0, 0.2]),
            Err(FilmBaseError::NotPositive {
                channel: 1,
                value: 0.0
            })
        );
        assert!(FilmBase::try_new([f32::NAN, 1.0, 1.0]).is_err());
    }

    #[test]
    fn serde_uses_a_plain_array_and_rejects_bad_values() {
        let base = FilmBase::try_new(TRUE_BASE).unwrap();
        let json = serde_json::to_string(&base).unwrap();
        assert_eq!(json, "[0.8,0.5,0.3]");
        assert_eq!(serde_json::from_str::<FilmBase>(&json).unwrap(), base);
        assert!(serde_json::from_str::<FilmBase>("[0.8,0.0,0.3]").is_err());
        let gray = FilmBase::try_gray(0.4).unwrap();
        assert_eq!(serde_json::to_string(&gray).unwrap(), "0.4");
        assert_eq!(serde_json::from_str::<FilmBase>("0.4").unwrap(), gray);
        assert!(serde_json::from_str::<FilmBase>("-0.4").is_err());
    }
}
