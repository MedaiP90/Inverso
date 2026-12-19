//! Shared image types for all processing crates.

use std::slice::ChunksExact;

use rayon::iter::ParallelIterator;
use rayon::slice::ChunksExact as ParChunksExact;
use rayon::slice::ParallelSlice;

use crate::color::Matrix3;

/// Number of channels in a [`LinearImage`] pixel.
pub const CHANNELS: usize = 3;

/// Error when the image data does not agree with the image size.
#[derive(Debug, PartialEq, thiserror::Error)]
pub enum ImageError {
    #[error("image size {width}x{height} is empty")]
    EmptySize { width: usize, height: usize },

    #[error("image size {width}x{height} is too large")]
    SizeOverflow { width: usize, height: usize },

    #[error("image {width}x{height} needs {expected} values, but the data has {actual}")]
    DataLength {
        width: usize,
        height: usize,
        expected: usize,
        actual: usize,
    },
}

/// Linear `f32` RGB image, interleaved and row-major.
///
/// Use this type for all processing steps. The values are scene-linear and
/// are not clamped. Only the final output image holds encoded values (see
/// [`OutputTransform::render`](crate::output::OutputTransform::render)).
#[derive(Clone, Debug, PartialEq)]
pub struct LinearImage {
    width: usize,
    height: usize,
    data: Vec<f32>,
}

impl LinearImage {
    /// Makes an image from interleaved RGB data.
    ///
    /// # Errors
    ///
    /// Returns an error if a size is zero, or if `data` does not have
    /// exactly `width * height * 3` values.
    pub fn try_new(width: usize, height: usize, data: Vec<f32>) -> Result<Self, ImageError> {
        if width == 0 || height == 0 {
            return Err(ImageError::EmptySize { width, height });
        }
        let expected = width
            .checked_mul(height)
            .and_then(|pixels| pixels.checked_mul(CHANNELS))
            .ok_or(ImageError::SizeOverflow { width, height })?;
        if data.len() != expected {
            return Err(ImageError::DataLength {
                width,
                height,
                expected,
                actual: data.len(),
            });
        }
        Ok(Self {
            width,
            height,
            data,
        })
    }

    /// Gives back the interleaved RGB data, so a step can change the
    /// pixels in place and make a new image from it with [`Self::try_new`].
    pub fn into_data(self) -> Vec<f32> {
        self.data
    }

    /// The interleaved RGB data, row by row.
    pub fn data(&self) -> &[f32] {
        &self.data
    }

    /// Width in pixels.
    pub fn width(&self) -> usize {
        self.width
    }

    /// Height in pixels.
    pub fn height(&self) -> usize {
        self.height
    }

    /// Returns the RGB value at (`x`, `y`), or `None` if it is outside the image.
    pub fn pixel(&self, x: usize, y: usize) -> Option<[f32; CHANNELS]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let start = (y * self.width + x) * CHANNELS;
        let rgb = &self.data[start..start + CHANNELS];
        Some([rgb[0], rgb[1], rgb[2]])
    }

    /// Iterates over the rows. Each row has `width * 3` values.
    pub fn rows(&self) -> ChunksExact<'_, f32> {
        self.data.chunks_exact(self.row_len())
    }

    /// Iterates over the rows in parallel with `rayon`.
    pub fn par_rows(&self) -> ParChunksExact<'_, f32> {
        self.data.par_chunks_exact(self.row_len())
    }

    /// Returns the bilinear interpolation at the position (`x`, `y`) in pixels.
    ///
    /// The center of pixel (i, j) is at (i + 0.5, j + 0.5). A position
    /// outside the image takes the value of the nearest edge.
    pub fn sample_bilinear(&self, x: f32, y: f32) -> [f32; CHANNELS] {
        let (x0, x1, fx) = neighbors(x, self.width);
        let (y0, y1, fy) = neighbors(y, self.height);
        let value = |x: usize, y: usize| &self.data[(y * self.width + x) * CHANNELS..][..CHANNELS];
        let (top_left, top_right) = (value(x0, y0), value(x1, y0));
        let (bottom_left, bottom_right) = (value(x0, y1), value(x1, y1));
        std::array::from_fn(|c| {
            let top = top_left[c] + (top_right[c] - top_left[c]) * fx;
            let bottom = bottom_left[c] + (bottom_right[c] - bottom_left[c]) * fx;
            top + (bottom - top) * fy
        })
    }

    /// Returns a copy with all values multiplied by `gain`.
    pub fn scaled(&self, gain: f32) -> Self {
        self.map_channels(|_, value| value * gain)
    }

    /// Returns the value at `percentile` (0.0–1.0) of each channel.
    pub fn channel_percentiles(&self, percentile: f64) -> [f32; CHANNELS] {
        std::array::from_fn(|channel| {
            let mut values: Vec<f32> = self
                .data
                .iter()
                .skip(channel)
                .step_by(CHANNELS)
                .copied()
                .collect();
            let index = ((values.len() - 1) as f64 * percentile).round() as usize;
            *values.select_nth_unstable_by(index, f32::total_cmp).1
        })
    }

    /// Returns a new image of the same size with `f(channel, value)` applied
    /// to each value, in parallel.
    pub(crate) fn map_channels(&self, f: impl Fn(usize, f32) -> f32 + Sync) -> Self {
        let data = self
            .data
            .par_chunks_exact(CHANNELS)
            .flat_map_iter(|pixel| pixel.iter().enumerate().map(|(c, &v)| f(c, v)))
            .collect();
        Self { data, ..*self }
    }

    /// Returns a new image of the same size with `f` applied to each pixel,
    /// in parallel.
    pub(crate) fn map_pixels(&self, f: impl Fn([f32; CHANNELS]) -> [f32; CHANNELS] + Sync) -> Self {
        let data = self
            .data
            .par_chunks_exact(CHANNELS)
            .flat_map_iter(|pixel| f([pixel[0], pixel[1], pixel[2]]))
            .collect();
        Self { data, ..*self }
    }

    fn row_len(&self) -> usize {
        self.width * CHANNELS
    }
}

/// Two neighbor pixel indices of a position on one axis, and the weight of
/// the second one. The center of pixel i is at i + 0.5. The indices are
/// clamped to `0..len`. `len` must be at least 1.
pub fn neighbors(position: f32, len: usize) -> (usize, usize, f32) {
    let max = (len - 1) as f32;
    let center = (position - 0.5).clamp(0.0, max);
    let first = center.floor();
    let second = (first + 1.0).min(max);
    (first as usize, second as usize, center - first)
}

/// Decoded input image in linear camera RGB, with its camera-to-XYZ matrix.
///
/// The matrix gives XYZ with a D65 white. For TIFF and JPEG input, "camera
/// RGB" is the RGB space of the file. The matrix travels with the image,
/// because the pipeline converts to the output color space only after the
/// inversion.
#[derive(Clone, Debug, PartialEq)]
pub struct CameraImage {
    pub image: LinearImage,
    pub camera_to_xyz: Matrix3,
}

#[cfg(test)]
mod tests {
    use rayon::iter::ParallelIterator;

    use super::*;

    fn two_by_one() -> LinearImage {
        LinearImage::try_new(2, 1, vec![0.1, 0.2, 0.3, 0.4, 0.5, 0.6]).unwrap()
    }

    #[test]
    fn try_new_rejects_wrong_data_length() {
        let result = LinearImage::try_new(2, 2, vec![0.0; 11]);
        assert_eq!(
            result,
            Err(ImageError::DataLength {
                width: 2,
                height: 2,
                expected: 12,
                actual: 11
            })
        );
    }

    #[test]
    fn try_new_rejects_empty_size() {
        let result = LinearImage::try_new(0, 5, Vec::new());
        assert_eq!(
            result,
            Err(ImageError::EmptySize {
                width: 0,
                height: 5
            })
        );
    }

    #[test]
    fn try_new_rejects_overflowing_size() {
        let result = LinearImage::try_new(usize::MAX, 2, Vec::new());
        assert!(matches!(result, Err(ImageError::SizeOverflow { .. })));
    }

    #[test]
    fn pixel_returns_interleaved_values() {
        let image = two_by_one();
        assert_eq!(image.pixel(1, 0), Some([0.4, 0.5, 0.6]));
        assert_eq!(image.pixel(2, 0), None);
        assert_eq!(image.pixel(0, 1), None);
    }

    #[test]
    fn sample_bilinear_interpolates_and_clamps() {
        let image = two_by_one();
        assert_eq!(image.sample_bilinear(0.5, 0.5), [0.1, 0.2, 0.3]);
        let middle = image.sample_bilinear(1.0, 0.5);
        assert!((middle[0] - 0.25).abs() < 1e-6);
        assert_eq!(image.sample_bilinear(-3.0, 9.0), [0.1, 0.2, 0.3]);
        assert_eq!(image.sample_bilinear(5.0, -1.0), [0.4, 0.5, 0.6]);
    }

    #[test]
    fn rows_and_par_rows_agree() {
        let image = LinearImage::try_new(1, 3, (0..9).map(|v| v as f32).collect()).unwrap();
        let rows: Vec<&[f32]> = image.rows().collect();
        let par_rows: Vec<&[f32]> = image.par_rows().collect();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[2], &[6.0, 7.0, 8.0]);
        assert_eq!(rows, par_rows);
    }
}
