//! Fine per-frame corrections: exposure and white balance.
//!
//! The corrections act on the normalized densities, before the tone curve,
//! so the curve shapes the corrected values as it shapes any other value.
//! They move the end points of each channel and do not touch the image:
//! normalizing with the moved end points gives the normalized value plus an
//! offset, without an extra pass over the pixels.
//!
//! All offsets are densities scaled by the mean span of the end points. So
//! an exposure change moves all channels by the same normalized value, and
//! grays stay neutral even when the channel spans are different.

use std::f32::consts::LOG10_2;

use crate::channels::EndPoints;
use crate::density::DensityRange;
use crate::image::CHANNELS;

/// Smallest and largest exposure correction in EV.
pub const EXPOSURE_RANGE: (f32, f32) = (-2.0, 2.0);

/// Smallest and largest temperature or tint value.
pub const WHITE_BALANCE_RANGE: (f32, f32) = (-1.0, 1.0);

/// Density offset of a temperature or tint value of 1.0. The corrections
/// are fine: a cast larger than this is a wrong film base or end point.
const WHITE_BALANCE_DENSITY: f32 = 0.15;

/// Smallest mean span, to prevent a division by zero.
const MIN_SPAN: f32 = 1e-6;

/// The fine corrections of one frame. The default changes nothing.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct Corrections {
    /// Exposure in EV: 1 EV is a density of log10(2) on all channels.
    pub exposure: f32,
    /// Blue-yellow axis in [`WHITE_BALANCE_RANGE`]; positive is warmer.
    pub temperature: f32,
    /// Green-magenta axis in [`WHITE_BALANCE_RANGE`]; positive is magenta.
    pub tint: f32,
}

impl Corrections {
    /// The end points that give the normalized values of `points` plus the
    /// offsets of the corrections. Gray end points (B&W film) get only the
    /// exposure, because white balance has no meaning without color.
    pub fn shift_end_points(&self, points: &EndPoints) -> EndPoints {
        let offsets = if points.is_gray() {
            [self.exposure_density(); CHANNELS]
        } else {
            self.density_offsets()
        };
        let ranges = points.channels();
        let mean_span = (ranges.iter().map(span).sum::<f32>() / CHANNELS as f32).max(MIN_SPAN);
        let mut shifted = ranges;
        for (range, offset) in shifted.iter_mut().zip(offsets) {
            // A normalized offset `n` needs the range to move by `-n * span`.
            let shift = offset / mean_span * span(range);
            *range = DensityRange::new(range.start - shift, range.end - shift);
        }
        points.like(shifted)
    }

    /// The slide black and white points (`log10` of linear values) that
    /// give the levels of `points` with the gain of the corrections: a
    /// density offset `d` is a gain of `10^d` on the scan. A gain keeps
    /// grays neutral on a slide, so the offsets need no span scaling.
    pub fn shift_slide_points(&self, points: &EndPoints) -> EndPoints {
        let mut shifted = points.channels();
        for (range, offset) in shifted.iter_mut().zip(self.density_offsets()) {
            *range = DensityRange::new(range.start - offset, range.end - offset);
        }
        points.like(shifted)
    }

    /// Gain of each channel (R, G, B) for linear camera RGB: a density offset
    /// `d` is a gain of `10^d`. A digital photo has no end points to move, so
    /// it uses the gains, with the same strength as a roll.
    pub fn gains(&self) -> [f32; CHANNELS] {
        self.density_offsets().map(|offset| 10f32.powf(offset))
    }

    /// Density offset of the exposure, the same on all channels.
    fn exposure_density(&self) -> f32 {
        clamp(self.exposure, EXPOSURE_RANGE) * LOG10_2
    }

    /// Density offset of each channel (R, G, B). Each white balance axis
    /// adds to one side and takes the same total from the other side, so it
    /// does not change the brightness much.
    fn density_offsets(&self) -> [f32; CHANNELS] {
        let exposure = self.exposure_density();
        let warm = clamp(self.temperature, WHITE_BALANCE_RANGE) * WHITE_BALANCE_DENSITY;
        let magenta = clamp(self.tint, WHITE_BALANCE_RANGE) * WHITE_BALANCE_DENSITY;
        [
            exposure + warm / 2.0 + magenta / 2.0,
            exposure + warm / 2.0 - magenta,
            exposure - warm + magenta / 2.0,
        ]
    }
}

fn clamp(value: f32, (min, max): (f32, f32)) -> f32 {
    value.clamp(min, max)
}

fn span(range: &DensityRange) -> f32 {
    range.end - range.start
}

#[cfg(test)]
mod tests {
    use super::*;

    const RANGES: [DensityRange; CHANNELS] = [
        DensityRange {
            start: 0.1,
            end: 1.9,
        },
        DensityRange {
            start: 0.2,
            end: 1.6,
        },
        DensityRange {
            start: 0.15,
            end: 1.2,
        },
    ];

    const POINTS: EndPoints = EndPoints::Rgb(RANGES);

    const DENSITIES: [f32; 5] = [-0.2, 0.1, 0.7, 1.4, 2.5];

    fn normalized(ranges: &[DensityRange; CHANNELS]) -> Vec<f32> {
        DENSITIES
            .iter()
            .flat_map(|density| ranges.iter().map(move |range| range.normalize(*density)))
            .collect()
    }

    fn exposure(ev: f32) -> Corrections {
        Corrections {
            exposure: ev,
            ..Corrections::default()
        }
    }

    #[test]
    fn zero_corrections_change_nothing() {
        let shifted = Corrections::default().shift_end_points(&POINTS);

        assert_eq!(shifted, POINTS);
    }

    #[test]
    fn exposure_up_then_down_gives_the_same_values() {
        let up = exposure(1.3).shift_end_points(&POINTS);
        let back = exposure(-1.3).shift_end_points(&up);

        for (value, expected) in normalized(&back.channels()).iter().zip(normalized(&RANGES)) {
            assert!((value - expected).abs() < 1e-6, "{value} is not {expected}");
        }
    }

    #[test]
    fn exposure_moves_all_channels_by_the_same_normalized_offset() {
        let shifted = exposure(1.0).shift_end_points(&POINTS).channels();
        let mean_span = RANGES.iter().map(span).sum::<f32>() / 3.0;

        for (before, after) in normalized(&RANGES).iter().zip(normalized(&shifted)) {
            let offset = after - before;
            assert!(
                (offset - LOG10_2 / mean_span).abs() < 1e-5,
                "offset is {offset}"
            );
        }
    }

    #[test]
    fn warmer_temperature_raises_red_and_lowers_blue() {
        let warm = Corrections {
            temperature: 1.0,
            ..Corrections::default()
        };
        let [red, green, blue] = warm.density_offsets();

        assert!(
            red > 0.0 && green > 0.0 && blue < 0.0,
            "{red} {green} {blue}"
        );
    }

    #[test]
    fn values_outside_the_range_are_clamped() {
        assert_eq!(
            exposure(5.0).density_offsets(),
            exposure(2.0).density_offsets()
        );
    }

    #[test]
    fn slide_exposure_doubles_the_levelled_value() {
        let points = EndPoints::Rgb([DensityRange::new(0.01f32.log10(), 0.8f32.log10()); 3]);
        let level = |points: &EndPoints, value: f32| {
            let range = points.channels()[0];
            let (black, white) = (10f32.powf(range.start), 10f32.powf(range.end));
            (value - black) / (white - black)
        };

        let brighter = exposure(1.0).shift_slide_points(&points);

        // A gain of 2 on the scan: the value of 0.2 levels as 0.4 did.
        assert!((level(&brighter, 0.2) - level(&points, 0.4)).abs() < 1e-5);
        assert_eq!(Corrections::default().shift_slide_points(&points), points);
    }

    #[test]
    fn gains_level_a_slide_as_the_moved_slide_points_do() {
        let corrections = Corrections {
            exposure: 0.5,
            temperature: 0.6,
            tint: -0.3,
        };
        let points = EndPoints::Rgb([DensityRange::new(-2.0, -0.1); 3]);
        let shifted = corrections.shift_slide_points(&points).channels();

        for (gain, range) in corrections.gains().iter().zip(shifted) {
            let with_gain = points.channels()[0].normalize((0.2 * gain).log10());
            let with_points = range.normalize(0.2f32.log10());
            assert!((with_gain - with_points).abs() < 1e-5, "gain {gain}");
        }
    }

    #[test]
    fn gray_end_points_get_only_the_exposure() {
        let gray = EndPoints::Gray(DensityRange::new(0.1, 1.5));
        let with_white_balance = Corrections {
            exposure: 1.0,
            temperature: 1.0,
            tint: -1.0,
        };

        let shifted = with_white_balance.shift_end_points(&gray);

        assert_eq!(shifted, exposure(1.0).shift_end_points(&gray));
        let EndPoints::Gray(range) = shifted else {
            panic!("{shifted:?} is not gray");
        };
        let offset = range.normalize(0.7) - DensityRange::new(0.1, 1.5).normalize(0.7);
        assert!((offset - LOG10_2 / 1.4).abs() < 1e-5, "offset is {offset}");
    }
}
