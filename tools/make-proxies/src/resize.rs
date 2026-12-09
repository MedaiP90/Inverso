//! Area-average downscale of a [`LinearImage`].

use inverso_core::LinearImage;
use inverso_core::image::CHANNELS;
use rayon::prelude::*;

/// Size of the proxy: the long side becomes `long_side`, the aspect ratio stays.
///
/// An image that is already small enough keeps its size, so the tool never
/// upscales.
pub fn proxy_size(width: usize, height: usize, long_side: usize) -> (usize, usize) {
    let long = width.max(height);
    if long <= long_side {
        return (width, height);
    }
    let scale = long_side as f64 / long as f64;
    let shrink = |side: usize| ((side as f64 * scale).round() as usize).clamp(1, long_side);
    (shrink(width), shrink(height))
}

/// Downscales with an area-average filter: each output pixel is the mean of
/// the source area that it covers, with partial weights for cut pixels.
///
/// The filter is separable: first the rows, then the columns.
pub fn resize_area(image: &LinearImage, width: usize, height: usize) -> LinearImage {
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

    #[test]
    fn proxy_size_keeps_aspect_ratio() {
        assert_eq!(proxy_size(6000, 4000, 1000), (1000, 667));
        assert_eq!(proxy_size(4000, 6000, 1000), (667, 1000));
    }

    #[test]
    fn proxy_size_does_not_upscale() {
        assert_eq!(proxy_size(800, 600, 1000), (800, 600));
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
    fn resize_area_averages_blocks() {
        // 4x2 image: left 2x2 block is 1.0, right 2x2 block is 3.0.
        let row = [1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 3.0, 3.0, 3.0, 3.0, 3.0, 3.0];
        let image = LinearImage::try_new(4, 2, [row, row].concat()).unwrap();

        let small = resize_area(&image, 2, 1);

        assert_eq!(small.pixel(0, 0), Some([1.0; 3]));
        assert_eq!(small.pixel(1, 0), Some([3.0; 3]));
    }
}
