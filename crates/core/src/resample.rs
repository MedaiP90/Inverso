//! Resampling of a [`LinearImage`]: area-average downscale and rotated crop.

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::image::{CHANNELS, LinearImage};

/// Rectangle in normalized coordinates (0.0–1.0) of the source image.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct NormRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// Size difference of the red and blue images against the green image, from
/// the lateral chromatic aberration of the scanning lens. A value of 0.001
/// moves a point at 1000 px from the scan center by 1 px.
///
/// Sign: with the shift `s`, the scan has `C(r) = G(r · (1 + s))`, where `r`
/// is the vector from the scan center. The corrected channel is
/// `C'(r) = C(r · (1 − s))`. Green never moves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ColorShift {
    pub red: f32,
    pub blue: f32,
}

/// Downscales so that the long side becomes `long_side`. The aspect ratio stays.
///
/// Each output pixel is the mean of the source area that it covers, so the
/// mean value of the image stays the same. An image that is already small
/// enough is returned as a copy, because this function never upscales.
pub fn downscale(image: &LinearImage, long_side: usize) -> LinearImage {
    let (width, height) = target_size(image.width(), image.height(), long_side);
    if (width, height) == (image.width(), image.height()) {
        return image.clone();
    }
    resize_area(image, width, height)
}

/// Crops a rotated rectangle and returns it as an upright image.
///
/// `rect` is in normalized coordinates of the source image before rotation.
/// The rectangle turns by `angle_deg` around its center, positive = clockwise
/// in image coordinates (y points down). The output has the pixel size of
/// `rect`. Bilinear interpolation gives the values; positions outside the
/// source take the value of the nearest edge.
pub fn crop_rotate(image: &LinearImage, rect: NormRect, angle_deg: f32) -> LinearImage {
    let crop = CropGeometry::new(image.width(), image.height(), rect, angle_deg);
    crop_with_geometry(image, &crop)
}

/// The same crop as [`crop_rotate`], with a geometry made for the size of
/// `image`. It also corrects the [`ColorShift`] of the geometry.
pub fn crop_with_geometry(image: &LinearImage, crop: &CropGeometry) -> LinearImage {
    let (width, height) = (crop.width, crop.height);
    let has_shift = crop.color_shift != ColorShift::default();
    let row_len = width * CHANNELS;

    let mut data = vec![0.0; row_len * height];
    data.par_chunks_exact_mut(row_len)
        .enumerate()
        .for_each(|(row, out)| {
            let local_y = row as f32 + 0.5 - height as f32 / 2.0;
            for (column, pixel) in out.as_chunks_mut::<CHANNELS>().0.iter_mut().enumerate() {
                let local_x = column as f32 + 0.5 - width as f32 / 2.0;
                let (x, y) = crop.source_position(local_x, local_y);
                *pixel = image.sample_bilinear(x, y);
                if has_shift {
                    let (red_x, red_y) = crop.shifted_position(x, y, crop.color_shift.red);
                    let (blue_x, blue_y) = crop.shifted_position(x, y, crop.color_shift.blue);
                    pixel[0] = image.sample_bilinear(red_x, red_y)[0];
                    pixel[2] = image.sample_bilinear(blue_x, blue_y)[2];
                }
            }
        });

    // The sizes are at least 1 and the data length is width * height * 3.
    LinearImage::try_new(width, height, data).expect("crop keeps a valid image size")
}

/// The pixel geometry of [`crop_rotate`] for a source image of a given
/// size: the output size, the turn around the crop center, and the color
/// shift around the source center.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CropGeometry {
    /// Output size in pixels, at least 1.
    pub width: usize,
    pub height: usize,
    /// Center of the crop in source pixels.
    pub center_x: f32,
    pub center_y: f32,
    /// Sine and cosine of the turn.
    pub sin: f32,
    pub cos: f32,
    /// Center of the source image in pixels.
    pub source_center_x: f32,
    pub source_center_y: f32,
    /// The shift to correct. It is relative to the source center, because
    /// the optical axis of the scanning lens is there.
    pub color_shift: ColorShift,
}

impl CropGeometry {
    /// The geometry of the crop `rect` turned by `angle_deg` (see
    /// [`crop_rotate`]) in a source of `source_width` × `source_height`,
    /// with no color shift.
    pub fn new(source_width: usize, source_height: usize, rect: NormRect, angle_deg: f32) -> Self {
        let (source_width, source_height) = (source_width as f32, source_height as f32);
        let (sin, cos) = angle_deg.to_radians().sin_cos();
        Self {
            width: ((rect.width * source_width).round() as usize).max(1),
            height: ((rect.height * source_height).round() as usize).max(1),
            center_x: (rect.x + rect.width / 2.0) * source_width,
            center_y: (rect.y + rect.height / 2.0) * source_height,
            sin,
            cos,
            source_center_x: source_width / 2.0,
            source_center_y: source_height / 2.0,
            color_shift: ColorShift::default(),
        }
    }

    /// The same crop with the correction of `color_shift`.
    #[must_use]
    pub fn with_color_shift(self, color_shift: ColorShift) -> Self {
        Self {
            color_shift,
            ..self
        }
    }

    /// Source position of the output point at (`local_x`, `local_y`)
    /// pixels from the crop center.
    fn source_position(&self, local_x: f32, local_y: f32) -> (f32, f32) {
        (
            self.center_x + local_x * self.cos - local_y * self.sin,
            self.center_y + local_x * self.sin + local_y * self.cos,
        )
    }

    /// Where to sample a channel with the given `shift` for the source
    /// position (`x`, `y`): `center + (p − center) · (1 − shift)`, in a form
    /// that keeps `p` exact for a zero shift.
    fn shifted_position(&self, x: f32, y: f32, shift: f32) -> (f32, f32) {
        (
            x - (x - self.source_center_x) * shift,
            y - (y - self.source_center_y) * shift,
        )
    }
}

/// Mirrors `image` horizontally if `mirror` is `true`, then turns it
/// `quarter_turns` × 90° clockwise. With no change, the image is returned
/// without a copy.
pub fn orient(image: LinearImage, mirror: bool, quarter_turns: u8) -> LinearImage {
    if !mirror && quarter_turns.is_multiple_of(4) {
        return image;
    }
    let (width, height) = (image.width(), image.height());
    let (width, height, data) = orient_pixels(
        &image.into_data(),
        width,
        height,
        CHANNELS,
        mirror,
        quarter_turns,
    );
    // The data has the same values in a new order.
    LinearImage::try_new(width, height, data).expect("orientation keeps a valid image size")
}

/// The same transform as [`orient`] for any interleaved pixels with
/// `channels` values each, such as an 8-bit RGBA preview. Returns the new
/// width, the new height, and the pixels.
pub fn orient_pixels<T: Copy>(
    pixels: &[T],
    width: usize,
    height: usize,
    channels: usize,
    mirror: bool,
    quarter_turns: u8,
) -> (usize, usize, Vec<T>) {
    let turns = quarter_turns % 4;
    let (out_width, out_height) = if turns % 2 == 1 {
        (height, width)
    } else {
        (width, height)
    };
    let mut out = Vec::with_capacity(pixels.len());
    for y in 0..out_height {
        for x in 0..out_width {
            // Undo the turn, then the mirror, to find the source pixel.
            let (source_x, source_y) = match turns {
                0 => (x, y),
                1 => (y, height - 1 - x),
                2 => (width - 1 - x, height - 1 - y),
                _ => (width - 1 - y, x),
            };
            let source_x = if mirror {
                width - 1 - source_x
            } else {
                source_x
            };
            let start = (source_y * width + source_x) * channels;
            out.extend_from_slice(&pixels[start..start + channels]);
        }
    }
    (out_width, out_height, out)
}

/// Size with the long side at most `long_side` and the same aspect ratio.
fn target_size(width: usize, height: usize, long_side: usize) -> (usize, usize) {
    let long = width.max(height);
    if long <= long_side {
        return (width, height);
    }
    let scale = long_side as f64 / long as f64;
    let shrink = |side: usize| ((side as f64 * scale).round() as usize).clamp(1, long_side);
    (shrink(width), shrink(height))
}

/// Area-average resize to a smaller size, with partial weights for cut
/// pixels. The filter is separable: first the rows, then the columns.
fn resize_area(image: &LinearImage, width: usize, height: usize) -> LinearImage {
    let column_weights = area_weights(image.width(), width);
    let row_weights = area_weights(image.height(), height);
    let out_row_len = width * CHANNELS;

    let narrow_rows: Vec<Vec<f32>> = image
        .par_rows()
        .map(|row| {
            let source_pixels = row.as_chunks::<CHANNELS>().0;
            let mut out = vec![0.0; out_row_len];
            for (pixel, weights) in out
                .as_chunks_mut::<CHANNELS>()
                .0
                .iter_mut()
                .zip(&column_weights)
            {
                for &(x, weight) in weights {
                    for (value, &sample) in pixel.iter_mut().zip(&source_pixels[x]) {
                        *value += weight * sample;
                    }
                }
            }
            out
        })
        .collect();

    let mut data = vec![0.0; out_row_len * height];
    data.par_chunks_exact_mut(out_row_len)
        .zip(&row_weights)
        .for_each(|(out, weights)| {
            for &(y, weight) in weights {
                for (value, &sample) in out.iter_mut().zip(&narrow_rows[y]) {
                    *value += weight * sample;
                }
            }
        });

    // The sizes come from a valid image and are not zero, so the data length always agrees.
    LinearImage::try_new(width, height, data).expect("resize keeps a valid image size")
}

/// For each output index, the source indices it covers and their weights.
/// The weights of one output index add up to 1.
fn area_weights(source_len: usize, target_len: usize) -> Vec<Vec<(usize, f32)>> {
    let scale = source_len as f64 / target_len as f64;
    (0..target_len)
        .map(|index| {
            let start = index as f64 * scale;
            let end = start + scale;
            let first = start.floor() as usize;
            let last = (end.ceil() as usize).min(source_len);
            (first..last)
                .map(|source| {
                    let overlap = end.min(source as f64 + 1.0) - start.max(source as f64);
                    (source, (overlap / scale) as f32)
                })
                .collect()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL: NormRect = NormRect {
        x: 0.0,
        y: 0.0,
        width: 1.0,
        height: 1.0,
    };

    /// The first channel of each pixel, row by row.
    fn values(image: &LinearImage) -> Vec<f32> {
        image.rows().flatten().step_by(CHANNELS).copied().collect()
    }

    #[test]
    fn a_quarter_turn_moves_the_left_column_to_the_top_row() {
        let turned = orient(numbered(3, 2), false, 1);

        assert_eq!((turned.width(), turned.height()), (2, 3));
        // Input rows: [0 1 2], [3 4 5]. Clockwise: [3 0], [4 1], [5 2].
        assert_eq!(values(&turned), [3.0, 0.0, 4.0, 1.0, 5.0, 2.0]);
    }

    #[test]
    fn half_and_three_quarter_turns_match_repeated_quarter_turns() {
        let once = |image| orient(image, false, 1);
        assert_eq!(orient(numbered(3, 2), false, 2), once(once(numbered(3, 2))));
        assert_eq!(
            orient(numbered(3, 2), false, 3),
            once(once(once(numbered(3, 2))))
        );
        assert_eq!(orient(numbered(3, 2), false, 4), numbered(3, 2));
    }

    #[test]
    fn the_mirror_comes_before_the_turn() {
        let mirrored = orient(numbered(3, 2), true, 0);
        assert_eq!(values(&mirrored), [2.0, 1.0, 0.0, 5.0, 4.0, 3.0]);

        // Mirrored rows [2 1 0], [5 4 3], then turned clockwise.
        let turned = orient(numbered(3, 2), true, 1);
        assert_eq!(values(&turned), [5.0, 2.0, 4.0, 1.0, 3.0, 0.0]);
    }

    /// Image where each pixel has the value `y * width + x` in all channels.
    fn numbered(width: usize, height: usize) -> LinearImage {
        let data = (0..width * height)
            .flat_map(|index| [index as f32; CHANNELS])
            .collect();
        LinearImage::try_new(width, height, data).unwrap()
    }

    fn mean(image: &LinearImage) -> f64 {
        let values: Vec<f32> = image.rows().flatten().copied().collect();
        values.iter().map(|&v| f64::from(v)).sum::<f64>() / values.len() as f64
    }

    fn assert_pixels(image: &LinearImage, expected: &[f32]) {
        let actual: Vec<f32> = image.rows().flatten().step_by(CHANNELS).copied().collect();
        assert_eq!(actual.len(), expected.len());
        for (a, e) in actual.iter().zip(expected) {
            assert!((a - e).abs() < 1e-4, "{actual:?} != {expected:?}");
        }
    }

    #[test]
    fn target_size_keeps_aspect_ratio() {
        assert_eq!(target_size(6000, 4000, 1000), (1000, 667));
        assert_eq!(target_size(4000, 6000, 1000), (667, 1000));
    }

    #[test]
    fn downscale_returns_small_image_unchanged() {
        let image = numbered(8, 6);
        assert_eq!(downscale(&image, 10), image);
    }

    #[test]
    fn area_weights_split_cut_pixels() {
        let weights = area_weights(3, 2);
        let close = |a: f32, b: f32| (a - b).abs() < 1e-6;
        assert_eq!(weights[0].len(), 2);
        assert!(close(weights[0][0].1, 2.0 / 3.0) && close(weights[0][1].1, 1.0 / 3.0));
        assert_eq!((weights[1][0].0, weights[1][1].0), (1, 2));
        for pixel in &weights {
            assert!(close(pixel.iter().map(|(_, w)| w).sum(), 1.0));
        }
    }

    #[test]
    fn downscale_averages_blocks() {
        // 4x2 image: left 2x2 block is 1.0, right 2x2 block is 3.0.
        let row = [1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 3.0, 3.0, 3.0, 3.0, 3.0, 3.0];
        let image = LinearImage::try_new(4, 2, [row, row].concat()).unwrap();

        let small = downscale(&image, 2);

        assert_eq!((small.width(), small.height()), (2, 1));
        assert_pixels(&small, &[1.0, 3.0]);
    }

    #[test]
    fn downscale_keeps_mean_value() {
        let image = numbered(101, 67);
        let small = downscale(&image, 20);
        assert_eq!((small.width(), small.height()), (20, 13));
        let relative = (mean(&small) - mean(&image)).abs() / mean(&image);
        assert!(relative < 1e-5, "relative mean error {relative}");
    }

    #[test]
    fn crop_rotate_without_angle_copies_pixels() {
        let image = numbered(4, 4);
        let rect = NormRect {
            x: 0.25,
            y: 0.25,
            width: 0.5,
            height: 0.5,
        };
        let crop = crop_rotate(&image, rect, 0.0);
        assert_eq!((crop.width(), crop.height()), (2, 2));
        assert_pixels(&crop, &[5.0, 6.0, 9.0, 10.0]);
    }

    #[test]
    fn crop_rotate_turns_rectangle_clockwise() {
        // 0 1 2
        // 3 4 5
        // 6 7 8
        // Turned clockwise, the top-left corner of the rectangle is at the
        // top-right of the source, so the output is the source turned
        // counterclockwise.
        let crop = crop_rotate(&numbered(3, 3), FULL, 90.0);
        assert_pixels(&crop, &[2.0, 5.0, 8.0, 1.0, 4.0, 7.0, 0.0, 3.0, 6.0]);
    }

    #[test]
    fn crop_rotate_keeps_rectangle_pixel_size() {
        let crop = crop_rotate(&numbered(10, 8), FULL, 3.0);
        assert_eq!((crop.width(), crop.height()), (10, 8));
    }

    const SHIFT: ColorShift = ColorShift {
        red: 0.01,
        blue: -0.008,
    };

    /// A crop away from the scan center, with a turn.
    const OFF_CENTER: NormRect = NormRect {
        x: 0.08,
        y: 0.1,
        width: 0.4,
        height: 0.35,
    };

    /// A smooth neutral scene as a lens with [`SHIFT`] scans it:
    /// `C(r) = G(r · (1 + s))` from the scan center.
    fn shifted_scan() -> LinearImage {
        let (width, height) = (400, 300);
        let (center_x, center_y) = (width as f32 / 2.0, height as f32 / 2.0);
        let scene = |x: f32, y: f32| 0.5 + 0.2 * (x / 11.0).sin() + 0.2 * (y / 13.0).cos();
        let data = (0..height)
            .flat_map(|y| (0..width).map(move |x| (x as f32 + 0.5, y as f32 + 0.5)))
            .flat_map(|(x, y)| {
                [SHIFT.red, 0.0, SHIFT.blue].map(|shift| {
                    scene(
                        center_x + (x - center_x) * (1.0 + shift),
                        center_y + (y - center_y) * (1.0 + shift),
                    )
                })
            })
            .collect();
        LinearImage::try_new(width, height, data).unwrap()
    }

    /// Mean of `|channel − green|`.
    fn mean_error(image: &LinearImage, channel: usize) -> f32 {
        let pixels = image.data().as_chunks::<CHANNELS>().0;
        let sum: f32 = pixels.iter().map(|p| (p[channel] - p[1]).abs()).sum();
        sum / pixels.len() as f32
    }

    /// The correction removes at least 90 % of the red and blue errors.
    fn assert_shift_is_corrected(rect: NormRect, angle_deg: f32) {
        let scan = shifted_scan();
        let crop = CropGeometry::new(scan.width(), scan.height(), rect, angle_deg);
        let before = crop_with_geometry(&scan, &crop);
        let after = crop_with_geometry(&scan, &crop.with_color_shift(SHIFT));
        for channel in [0, 2] {
            let (before, after) = (mean_error(&before, channel), mean_error(&after, channel));
            assert!(
                after <= 0.1 * before,
                "channel {channel}: error {before} before, {after} after"
            );
        }
    }

    #[test]
    fn color_shift_is_corrected_in_a_centered_crop() {
        let rect = NormRect {
            x: 0.1,
            y: 0.1,
            width: 0.8,
            height: 0.8,
        };
        assert_shift_is_corrected(rect, 0.0);
    }

    #[test]
    fn color_shift_is_relative_to_the_scan_center_in_a_turned_crop() {
        assert_shift_is_corrected(OFF_CENTER, 5.0);
    }

    #[test]
    fn color_shift_does_not_move_green() {
        let scan = shifted_scan();
        let crop = CropGeometry::new(scan.width(), scan.height(), OFF_CENTER, 5.0);
        let green = |image: &LinearImage| -> Vec<f32> {
            image
                .data()
                .iter()
                .skip(1)
                .step_by(CHANNELS)
                .copied()
                .collect()
        };
        assert_eq!(
            green(&crop_with_geometry(&scan, &crop.with_color_shift(SHIFT))),
            green(&crop_with_geometry(&scan, &crop))
        );
    }

    #[test]
    fn zero_color_shift_takes_the_plain_bilinear_samples() {
        let scan = shifted_scan();
        let crop = CropGeometry::new(scan.width(), scan.height(), OFF_CENTER, 5.0);
        let expected: Vec<f32> = (0..crop.height)
            .flat_map(|y| (0..crop.width).map(move |x| (x, y)))
            .flat_map(|(x, y)| {
                let (x, y) = crop.source_position(
                    x as f32 + 0.5 - crop.width as f32 / 2.0,
                    y as f32 + 0.5 - crop.height as f32 / 2.0,
                );
                scan.sample_bilinear(x, y)
            })
            .collect();
        assert_eq!(crop_rotate(&scan, OFF_CENTER, 5.0).data(), expected);
    }
}
