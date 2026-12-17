//! Slide (E-6) conversion: no inversion, only levels between a black and a
//! white point.
//!
//! The black and white points use the same `EndPoints` type as the density
//! end points of a negative, but hold `log10` of linear camera values. In
//! this log space a black point near zero still has room in the histogram,
//! and dark values are low, as on the print. The levels themselves are
//! linear, because the dark border of a slide is flare and scanner black
//! that adds to each value.

use crate::channels::EndPoints;
use crate::color::srgb_encode;
use crate::density::{DensityError, DensityHistogram, DensityRange};
use crate::film_base::FilmBase;
use crate::image::{CHANNELS, LinearImage};

/// Smallest linear value. It avoids `log10(0)` and keeps a black point
/// sample of scanner black (zero or below after the black level) positive.
pub const MIN_SLIDE_VALUE: f32 = 1e-6;

/// Percentile of a frame that gives the black point when the frame
/// detection finds no dark border. The darkest pixels of a slide scan are
/// the border or the holder.
pub const SLIDE_BLACK_PERCENTILE: f64 = 0.005;

/// Smallest log span between the black and the white point. A white point
/// sample of dark content can otherwise put it at or below the black point.
const MIN_LOG_SPAN: f32 = 0.1;

/// Pixels whose levelled mean is in this range are the midtones of the
/// gray-world balance. Shadows hold noise and highlights clip.
const MIDTONES: (f32, f32) = (0.1, 0.8);

/// `log10` of each linear value: the space of the slide black and white
/// points and of the slide histogram.
pub fn log_values(image: &LinearImage) -> LinearImage {
    image.map_channels(|_, value| value.max(MIN_SLIDE_VALUE).log10())
}

/// Black and white point of each channel: the black point is `black`, the
/// white point the value at `high` (0.0–1.0) of the `histogram` of
/// [`log_values`].
///
/// # Errors
///
/// Returns an error if `high` is not in 0..=1 or the histogram is empty.
pub fn slide_end_points(
    black: &FilmBase,
    histogram: &DensityHistogram,
    high: f64,
) -> Result<EndPoints, DensityError> {
    if !(0.0..=1.0).contains(&high) {
        return Err(DensityError::InvalidPercentiles { low: 0.0, high });
    }
    let mut ranges = [DensityRange::new(0.0, 0.0); CHANNELS];
    for (channel, (range, black)) in ranges.iter_mut().zip(black.channels()).enumerate() {
        let white = histogram
            .percentile(channel, high)
            .ok_or(DensityError::EmptyHistogram)?;
        *range = log_range(black.log10(), white);
    }
    Ok(black.values().like(ranges))
}

/// The automatic `points` with the black point `black`; with `None`,
/// `points` as they are. The white point does not depend on the black
/// point, so it stays.
pub fn rebase_slide_points(points: EndPoints, black: Option<FilmBase>) -> EndPoints {
    let Some(black) = black else {
        return points;
    };
    let mut ranges = points.channels();
    for (range, black) in ranges.iter_mut().zip(black.channels()) {
        *range = log_range(black.log10(), range.end);
    }
    points.like(ranges)
}

/// Linear levels of each channel between its black and white point, then
/// display-encoded for the tone curve. With the identity curve and an sRGB
/// output, a slide gives its linear values back between the two points.
/// The result is not clamped.
pub fn levels(image: &LinearImage, points: &EndPoints) -> LinearImage {
    let levels = slide_levels(points);
    image.map_channels(|c, value| srgb_encode(level(value, levels[c])))
}

/// The linear black value and the divisor of the levels of each channel:
/// a value maps to `(value - black) / divisor`.
pub fn slide_levels(points: &EndPoints) -> [(f32, f32); CHANNELS] {
    linear_points(points).map(|(black, white)| (black, (white - black).max(MIN_SLIDE_VALUE)))
}

/// The `points` with a white point per channel that makes the mean of the
/// midtones neutral (gray world). The mean brightness of the midtones stays
/// the same. Without midtones, `points` as they are.
pub fn gray_world(image: &LinearImage, points: &EndPoints) -> EndPoints {
    let linear = linear_points(points);
    let levels = slide_levels(points);
    let mut sums = [0.0_f64; CHANNELS];
    let mut count = 0_u64;
    for pixel in image.rows().flat_map(|row| row.as_chunks::<CHANNELS>().0) {
        let levelled: [f32; CHANNELS] = std::array::from_fn(|c| level(pixel[c], levels[c]));
        let mean = levelled.iter().sum::<f32>() / CHANNELS as f32;
        if (MIDTONES.0..=MIDTONES.1).contains(&mean) {
            for (sum, value) in sums.iter_mut().zip(levelled) {
                *sum += f64::from(value);
            }
            count += 1;
        }
    }
    if count == 0 || sums.iter().any(|sum| *sum <= 0.0) {
        return *points;
    }
    let target = sums.iter().sum::<f64>() / CHANNELS as f64;
    let mut ranges = points.channels();
    for ((range, (black, white)), sum) in ranges.iter_mut().zip(linear).zip(sums) {
        // A gain `g` on the levelled value is a white point at `1 / g` of the span.
        let span = (white - black) * (sum / target) as f32;
        range.end = (black + span).max(MIN_SLIDE_VALUE).log10();
    }
    points.like(ranges)
}

/// Linear black and white value of each channel.
fn linear_points(points: &EndPoints) -> [(f32, f32); CHANNELS] {
    points
        .channels()
        .map(|range| (10f32.powf(range.start), 10f32.powf(range.end)))
}

fn level(value: f32, (black, divisor): (f32, f32)) -> f32 {
    (value - black) / divisor
}

fn log_range(black: f32, white: f32) -> DensityRange {
    DensityRange::new(black, white.max(black + MIN_LOG_SPAN))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_utils::gradient_positive;

    const BLACK: [f32; CHANNELS] = [0.004, 0.006, 0.01];
    const WHITE: [f32; CHANNELS] = [0.7, 0.8, 0.6];

    /// A scan of a slide: the black point plus each positive value times
    /// the span of its channel.
    fn slide(positive: &LinearImage) -> LinearImage {
        positive.map_channels(|c, value| BLACK[c] + value * (WHITE[c] - BLACK[c]))
    }

    fn points() -> EndPoints {
        EndPoints::Rgb(std::array::from_fn(|c| {
            DensityRange::new(BLACK[c].log10(), WHITE[c].log10())
        }))
    }

    #[test]
    fn levels_give_the_positive_back() {
        let positive = gradient_positive(60, 4);

        let levelled = levels(&slide(&positive), &points());

        for (value, expected) in levelled.rows().flatten().zip(positive.rows().flatten()) {
            assert!(
                (value - srgb_encode(*expected)).abs() < 1e-4,
                "{value} vs {expected}"
            );
        }
    }

    #[test]
    fn end_points_come_from_the_black_point_and_a_high_percentile() {
        let positive = gradient_positive(200, 4);
        let mut histogram = DensityHistogram::default();
        histogram.add(&log_values(&slide(&positive)));
        let black = FilmBase::try_new(BLACK).unwrap();

        let found = slide_end_points(&black, &histogram, 1.0)
            .unwrap()
            .channels();

        for c in 0..CHANNELS {
            assert!((found[c].start - BLACK[c].log10()).abs() < 1e-6);
            assert!((found[c].end - WHITE[c].log10()).abs() < 2e-3, "{found:?}");
        }
        assert!(slide_end_points(&black, &DensityHistogram::default(), 0.99).is_err());
    }

    #[test]
    fn a_new_black_point_keeps_the_white_point_and_a_minimum_span() {
        let black = FilmBase::try_new([0.01, 0.9, 0.01]).unwrap();

        let rebased = rebase_slide_points(points(), Some(black)).channels();

        assert!((rebased[0].start - 0.01f32.log10()).abs() < 1e-6);
        assert_eq!(rebased[0].end, points().channels()[0].end);
        assert!((rebased[1].end - rebased[1].start - MIN_LOG_SPAN).abs() < 1e-6);
        assert_eq!(rebase_slide_points(points(), None), points());
    }

    #[test]
    fn gray_world_keeps_a_neutral_image() {
        let scan = slide(&gradient_positive(60, 4));

        let balanced = gray_world(&scan, &points()).channels();

        for (got, want) in balanced.iter().zip(points().channels()) {
            assert!((got.end - want.end).abs() < 1e-4, "{got:?} vs {want:?}");
        }
    }

    #[test]
    fn gray_world_moves_a_color_cast_to_neutral() {
        let cast = gradient_positive(60, 4).map_channels(|c, value| value * [1.2, 1.0, 0.75][c]);
        let scan = slide(&cast);

        let balanced = levels(&scan, &gray_world(&scan, &points()));

        // A midtone of the gradient.
        let pixel = balanced.pixel(35, 0).unwrap();
        for value in pixel {
            assert!((value / pixel[1] - 1.0).abs() < 0.01, "{pixel:?}");
        }
    }
}
