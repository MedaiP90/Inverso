//! Flat-field correction: removes the light falloff and the unevenness of
//! the light source from a scan.

use rayon::prelude::*;

use crate::image::{CHANNELS, ImageError, LinearImage};
use crate::resample::downscale;

/// Long side of the stored flat field. The light falloff is smooth, so a
/// small map is enough, and the downscale also removes most of the noise.
const MAP_LONG_SIDE: usize = 512;

/// Box blur radius in map pixels, to remove the remaining noise and dust.
const BLUR_RADIUS: usize = 2;

/// Each channel is divided by this percentile of its values. A percentile
/// below 1.0 ignores hot pixels.
const REFERENCE_PERCENTILE: f64 = 0.999;

/// Smallest divisor. Darker flat-field areas carry no usable signal, and a
/// smaller divisor would only amplify noise.
pub const MIN_FLAT_DIVISOR: f32 = 0.01;

/// Largest relative difference of the aspect ratios of the flat field and
/// the corrected image.
const ASPECT_TOLERANCE: f64 = 0.01;

/// Error of the flat-field correction.
#[derive(Debug, PartialEq, thiserror::Error)]
pub enum FlatFieldError {
    #[error("flat-field channel {channel} has no light")]
    NoLight { channel: usize },

    #[error("flat-field aspect ratio {flat:.4} does not agree with image aspect ratio {image:.4}")]
    AspectRatio { flat: f64, image: f64 },

    #[error(transparent)]
    Image(#[from] ImageError),
}

/// Normalized photo of the light source without film.
#[derive(Clone, Debug, PartialEq)]
pub struct FlatField {
    map: LinearImage,
    aspect_ratio: f64,
}

impl FlatField {
    /// Makes a flat field from a linear photo of the light source.
    ///
    /// The photo is downscaled and blurred a little. Then each channel is
    /// divided by a high percentile of its values, so the brightest area
    /// is near 1.0. The exposure and the color of the photo do not matter.
    ///
    /// # Errors
    ///
    /// Returns an error if a channel has no light.
    pub fn from_image(image: &LinearImage) -> Result<Self, FlatFieldError> {
        let blurred = box_blur(&downscale(image, MAP_LONG_SIDE), BLUR_RADIUS)?;
        let reference = blurred.channel_percentiles(REFERENCE_PERCENTILE);
        if let Some(channel) = reference.iter().position(|&value| value <= 0.0) {
            return Err(FlatFieldError::NoLight { channel });
        }
        let data = blurred
            .rows()
            .flat_map(|row| row.as_chunks::<CHANNELS>().0)
            .flat_map(|pixel| std::array::from_fn::<f32, CHANNELS, _>(|c| pixel[c] / reference[c]))
            .collect();
        Ok(Self {
            map: LinearImage::try_new(blurred.width(), blurred.height(), data)?,
            aspect_ratio: aspect_ratio(image),
        })
    }

    /// Divides each pixel of `image` by the flat-field value at the same
    /// relative position.
    ///
    /// # Errors
    ///
    /// Returns an error if the aspect ratio of `image` is different from the
    /// aspect ratio of the flat-field photo.
    pub fn apply(&self, image: &LinearImage) -> Result<LinearImage, FlatFieldError> {
        self.map_for(image.width(), image.height())?;
        let scale_x = self.map.width() as f32 / image.width() as f32;
        let scale_y = self.map.height() as f32 / image.height() as f32;
        let row_len = image.width() * CHANNELS;

        let mut data = vec![0.0; row_len * image.height()];
        data.par_chunks_exact_mut(row_len)
            .zip(image.par_rows())
            .enumerate()
            .for_each(|(y, (out, row))| {
                let map_y = (y as f32 + 0.5) * scale_y;
                let pixels = row.as_chunks::<CHANNELS>().0;
                let out_pixels = out.as_chunks_mut::<CHANNELS>().0;
                for (x, (out_pixel, pixel)) in out_pixels.iter_mut().zip(pixels).enumerate() {
                    let flat = self.map.sample_bilinear((x as f32 + 0.5) * scale_x, map_y);
                    *out_pixel = std::array::from_fn(|c| pixel[c] / flat[c].max(MIN_FLAT_DIVISOR));
                }
            });
        Ok(LinearImage::try_new(image.width(), image.height(), data)?)
    }
}

impl FlatField {
    /// The normalized map, for an image of `width` × `height` pixels. Each
    /// image pixel is divided by the map value at the same relative
    /// position, at least [`MIN_FLAT_DIVISOR`].
    ///
    /// # Errors
    ///
    /// Returns an error if the aspect ratio of the image is different from
    /// the aspect ratio of the flat-field photo.
    pub fn map_for(&self, width: usize, height: usize) -> Result<&LinearImage, FlatFieldError> {
        let image_aspect = width as f64 / height as f64;
        if (image_aspect / self.aspect_ratio - 1.0).abs() > ASPECT_TOLERANCE {
            return Err(FlatFieldError::AspectRatio {
                flat: self.aspect_ratio,
                image: image_aspect,
            });
        }
        Ok(&self.map)
    }
}

fn aspect_ratio(image: &LinearImage) -> f64 {
    image.width() as f64 / image.height() as f64
}

/// Separable box blur with edge clamping: blur the rows, then blur the
/// rows of the transposed image.
fn box_blur(image: &LinearImage, radius: usize) -> Result<LinearImage, ImageError> {
    let pixels: Vec<[f32; CHANNELS]> = image
        .rows()
        .flat_map(|row| row.as_chunks::<CHANNELS>().0.iter().copied())
        .collect();
    let rows = blur_rows(&pixels, image.width(), radius);
    let columns = blur_rows(&transpose(&rows, image.width()), image.height(), radius);
    let data = transpose(&columns, image.height()).into_flattened();
    LinearImage::try_new(image.width(), image.height(), data)
}

fn blur_rows(pixels: &[[f32; CHANNELS]], width: usize, radius: usize) -> Vec<[f32; CHANNELS]> {
    let taps = (2 * radius + 1) as f32;
    pixels
        .chunks_exact(width)
        .flat_map(|row| {
            (0..width).map(move |x| {
                let mut sum = [0.0; CHANNELS];
                for offset in 0..=2 * radius {
                    let source = (x + offset).saturating_sub(radius).min(width - 1);
                    for (total, value) in sum.iter_mut().zip(row[source]) {
                        *total += value;
                    }
                }
                sum.map(|total| total / taps)
            })
        })
        .collect()
}

fn transpose(pixels: &[[f32; CHANNELS]], width: usize) -> Vec<[f32; CHANNELS]> {
    let height = pixels.len() / width;
    (0..width)
        .flat_map(|x| (0..height).map(move |y| pixels[y * width + x]))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    /// Smooth light falloff: 1.0 in the center, 0.6 in the corners.
    fn vignette(x: usize, y: usize, width: usize, height: usize) -> f32 {
        let dx = (x as f32 + 0.5) / width as f32 - 0.5;
        let dy = (y as f32 + 0.5) / height as f32 - 0.5;
        1.0 - 0.8 * (dx * dx + dy * dy)
    }

    /// Image with the vignette multiplied by a color.
    fn vignetted(width: usize, height: usize, color: [f32; CHANNELS]) -> LinearImage {
        let data = (0..height)
            .flat_map(|y| (0..width).map(move |x| (x, y)))
            .flat_map(|(x, y)| color.map(|c| c * vignette(x, y, width, height)))
            .collect();
        LinearImage::try_new(width, height, data).unwrap()
    }

    #[test]
    fn apply_removes_vignette_at_other_size() {
        let flat = FlatField::from_image(&vignetted(900, 600, [0.8, 0.6, 0.4])).unwrap();
        let color = [0.3, 0.2, 0.1];

        let corrected = flat.apply(&vignetted(300, 201, color)).unwrap();

        for row in corrected.rows() {
            for pixel in row.as_chunks::<CHANNELS>().0 {
                for (value, expected) in pixel.iter().zip(color) {
                    let error = (value / expected - 1.0).abs();
                    assert!(error < 0.01, "pixel {pixel:?}, error {error}");
                }
            }
        }
    }

    #[test]
    fn apply_rejects_other_aspect_ratio() {
        let flat = FlatField::from_image(&vignetted(60, 40, [1.0; CHANNELS])).unwrap();
        let result = flat.apply(&vignetted(40, 40, [1.0; CHANNELS]));
        assert!(matches!(result, Err(FlatFieldError::AspectRatio { .. })));
    }

    #[test]
    fn from_image_rejects_dark_channel() {
        let result = FlatField::from_image(&vignetted(30, 20, [1.0, 0.0, 1.0]));
        assert_eq!(result, Err(FlatFieldError::NoLight { channel: 1 }));
    }

    #[test]
    fn apply_clamps_small_divisor() {
        // Left half has light, right half is almost dark.
        let data = (0..20 * 10)
            .flat_map(|index| [if index % 20 < 10 { 1.0 } else { 1e-6 }; CHANNELS])
            .collect();
        let flat = FlatField::from_image(&LinearImage::try_new(20, 10, data).unwrap()).unwrap();

        let image = LinearImage::try_new(20, 10, vec![0.5; 20 * 10 * CHANNELS]).unwrap();
        let corrected = flat.apply(&image).unwrap();

        let right = corrected.pixel(19, 5).unwrap();
        assert!(
            (right[0] - 0.5 / MIN_FLAT_DIVISOR).abs() < 1e-3,
            "{right:?}"
        );
    }

    #[test]
    fn hot_pixels_do_not_set_the_reference() {
        let mut data = vec![0.5; 100 * 100 * CHANNELS];
        data[..CHANNELS].copy_from_slice(&[1000.0; CHANNELS]);
        let flat = FlatField::from_image(&LinearImage::try_new(100, 100, data).unwrap()).unwrap();
        let center = flat.map.pixel(50, 50).unwrap();
        assert!((center[0] - 1.0).abs() < 1e-6, "{center:?}");
    }

    #[test]
    #[ignore = "timing only; run with --release --ignored --nocapture"]
    fn time_24_megapixel_image() {
        let image = LinearImage::try_new(6000, 4000, vec![0.5; 6000 * 4000 * CHANNELS]).unwrap();
        let start = Instant::now();
        let flat = FlatField::from_image(&image).unwrap();
        println!("flat field from image: {:?}", start.elapsed());
        let start = Instant::now();
        let _ = flat.apply(&image).unwrap();
        println!("flat field apply: {:?}", start.elapsed());
        let start = Instant::now();
        let _ = crate::resample::downscale(&image, 1000);
        println!("downscale to 1000 px: {:?}", start.elapsed());
    }
}
