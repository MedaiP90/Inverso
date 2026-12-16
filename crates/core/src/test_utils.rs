//! Synthetic test images, for the tests of this crate and of other crates
//! (feature `test-utils`).

use crate::density::DensityRange;
use crate::film_base::FilmBase;
use crate::image::{CHANNELS, LinearImage};

/// Part of the width at the left of [`gradient_positive`] with value 0.0.
const UNEXPOSED_BORDER: f32 = 0.1;

/// Makes a negative from a positive with the inverse of the density model.
///
/// Each positive value `p` becomes the density
/// `start + p * (end - start)` of its channel range, and the negative
/// value is `base * 10^(-density)`. So `density` and `normalize` with the
/// same base and ranges give the positive again. Positive 0.0 with a range
/// start of 0.0 gives the film base.
pub fn synthetic_negative(
    positive: &LinearImage,
    base: &FilmBase,
    ranges: &[DensityRange; CHANNELS],
) -> LinearImage {
    let base = base.channels();
    positive.map_channels(|c, value| {
        let range = ranges[c];
        base[c] * 10f32.powf(-(range.start + value * (range.end - range.start)))
    })
}

/// Makes a neutral horizontal gradient from 0.0 to 1.0. The left 10% of
/// the width is 0.0, like unexposed film.
pub fn gradient_positive(width: usize, height: usize) -> LinearImage {
    let border = (width as f32 * UNEXPOSED_BORDER).round();
    let ramp = (width as f32 - 1.0 - border).max(1.0);
    let row: Vec<f32> = (0..width)
        .flat_map(|x| [((x as f32 - border) / ramp).max(0.0); CHANNELS])
        .collect();
    let data = row.repeat(height);
    // The data has exactly width * height * 3 values.
    LinearImage::try_new(width, height, data).expect("gradient has a valid image size")
}
