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

/// A grainy negative of a smooth scene with dark round specks: the film
/// `base` times `10^-density`, where the density is a slow wave around 0.6
/// with grain of about 0.015, plus `speck_density` inside each disc of
/// `speck_radius` pixels around a center of `specks`. A fixed seed makes
/// the same image each time.
pub fn speckled_negative(
    width: usize,
    height: usize,
    base: &FilmBase,
    specks: &[(f32, f32)],
    speck_radius: f32,
    speck_density: f32,
) -> LinearImage {
    let mut state: u64 = 17;
    // SplitMix64, mapped to 0.0..1.0.
    let mut uniform = || {
        state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) >> 40) as f32 / (1u64 << 24) as f32
    };
    let base = base.channels();
    let mut data = Vec::with_capacity(width * height * CHANNELS);
    for y in 0..height {
        for x in 0..width {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let in_speck = specks
                .iter()
                .any(|&(sx, sy)| (px - sx).hypot(py - sy) <= speck_radius);
            let scene = 0.6 + 0.1 * (px / 150.0).sin() * (py / 120.0).cos();
            let speck = if in_speck { speck_density } else { 0.0 };
            for channel_base in base {
                // The sum of four uniform values is about normal.
                let grain = (0..4).map(|_| uniform()).sum::<f32>() - 2.0;
                data.push(channel_base * 10f32.powf(-(scene + speck + 0.015 * grain)));
            }
        }
    }
    LinearImage::try_new(width, height, data).expect("the data has the size of the image")
}

/// Largest and mean absolute difference of each channel between two images.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChannelDifference {
    pub max: [f32; CHANNELS],
    pub mean: [f32; CHANNELS],
}

impl ChannelDifference {
    /// Compares `a` and `b`, which must have the same size.
    pub fn between(a: &LinearImage, b: &LinearImage) -> Self {
        assert_eq!(
            (a.width(), a.height()),
            (b.width(), b.height()),
            "the images have the same size"
        );
        let mut max = [0.0f32; CHANNELS];
        let mut sum = [0.0f64; CHANNELS];
        for (index, (x, y)) in a.data().iter().zip(b.data()).enumerate() {
            let channel = index % CHANNELS;
            let difference = (x - y).abs();
            max[channel] = max[channel].max(difference);
            sum[channel] += f64::from(difference);
        }
        let pixels = (a.width() * a.height()).max(1) as f64;
        Self {
            max,
            mean: sum.map(|total| (total / pixels) as f32),
        }
    }
}
