//! Shared image types for all processing crates.

use std::slice::ChunksExact;

use rayon::slice::ChunksExact as ParChunksExact;
use rayon::slice::ParallelSlice;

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
/// are not clamped.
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

    fn row_len(&self) -> usize {
        self.width * CHANNELS
    }
}

/// 3x3 color matrix, row-major. Multiply a column vector: `out = m * rgb`.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Matrix3(pub [[f32; 3]; 3]);

impl Matrix3 {
    /// The identity matrix.
    pub const IDENTITY: Self = Self([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]);
}

/// Decoded input image in linear camera RGB, with its camera-to-XYZ matrix.
///
/// The matrix travels with the image, because the pipeline converts to the
/// output color space only after the inversion.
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
    fn rows_and_par_rows_agree() {
        let image = LinearImage::try_new(1, 3, (0..9).map(|v| v as f32).collect()).unwrap();
        let rows: Vec<&[f32]> = image.rows().collect();
        let par_rows: Vec<&[f32]> = image.par_rows().collect();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[2], &[6.0, 7.0, 8.0]);
        assert_eq!(rows, par_rows);
    }
}
