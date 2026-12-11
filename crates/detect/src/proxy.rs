//! Detection proxy: a reduced copy of the scan in luminance and density.

use inverso_core::image::CHANNELS;
use inverso_core::{LinearImage, downscale};

/// Rec. 709 luminance weights of linear RGB.
const LUMINANCE_WEIGHTS: [f32; CHANNELS] = [0.2126, 0.7152, 0.0722];

/// Smallest luminance for the density, so that black gives a finite value.
pub(crate) const MIN_LUMINANCE: f32 = 1e-5;

/// Gaussian kernel radius in units of sigma. Three sigma keep 99.7% of the weight.
const KERNEL_RADIUS_SIGMAS: f32 = 3.0;

/// Reduced copy of one scan for the detection.
#[derive(Clone, Debug)]
pub struct Proxy {
    linear: LinearImage,
    luminance: Vec<f32>,
    blurred_density: Vec<f32>,
}

impl Proxy {
    /// Makes the proxy: area downscale to `long_side`, luminance, density,
    /// and a Gaussian blur of the density with `blur_sigma` (proxy pixels).
    pub fn new(scan: &LinearImage, long_side: usize, blur_sigma: f32) -> Self {
        let linear = downscale(scan, long_side);
        let luminance: Vec<f32> = linear
            .rows()
            .flat_map(|row| row.as_chunks::<CHANNELS>().0)
            .map(|&pixel| luminance(pixel))
            .collect();
        let density: Vec<f32> = luminance.iter().map(|&y| density(y)).collect();
        let blurred_density = gaussian_blur(&density, linear.width(), blur_sigma);
        Self {
            linear,
            luminance,
            blurred_density,
        }
    }

    /// Width in pixels.
    pub fn width(&self) -> usize {
        self.linear.width()
    }

    /// Height in pixels.
    pub fn height(&self) -> usize {
        self.linear.height()
    }

    /// Linear RGB proxy without blur, for the color tests of the masks.
    pub fn linear(&self) -> &LinearImage {
        &self.linear
    }

    /// Luminance `Y` of each pixel without blur, row-major.
    pub fn luminance(&self) -> &[f32] {
        &self.luminance
    }

    /// Blurred density of each pixel, row-major, for the edge gradients.
    pub fn blurred_density(&self) -> &[f32] {
        &self.blurred_density
    }

    /// Linear RGB value of the pixel with the row-major `index`.
    pub(crate) fn rgb(&self, index: usize) -> [f32; CHANNELS] {
        let width = self.width();
        // The index comes from a plane of the same size as the proxy.
        self.linear
            .pixel(index % width, index / width)
            .expect("internal error: pixel index is inside the proxy")
    }
}

/// Rec. 709 luminance of a linear RGB value.
pub fn luminance(rgb: [f32; CHANNELS]) -> f32 {
    rgb.iter().zip(LUMINANCE_WEIGHTS).map(|(v, w)| v * w).sum()
}

/// Density of a linear value: `-log10(value)`, with a floor for black.
pub fn density(value: f32) -> f32 {
    -value.max(MIN_LUMINANCE).log10()
}

/// Separable Gaussian blur of a row-major plane. Edge pixels repeat outward.
fn gaussian_blur(plane: &[f32], width: usize, sigma: f32) -> Vec<f32> {
    if sigma <= 0.0 {
        return plane.to_vec();
    }
    let kernel = gaussian_kernel(sigma);
    let height = plane.len() / width;
    let rows = convolve(plane, width, height, &kernel, (1, 0));
    convolve(&rows, width, height, &kernel, (0, 1))
}

/// Normalized Gaussian weights from `-radius` to `+radius`.
fn gaussian_kernel(sigma: f32) -> Vec<f32> {
    let radius = (KERNEL_RADIUS_SIGMAS * sigma).ceil() as i32;
    let weights: Vec<f32> = (-radius..=radius)
        .map(|offset| (-(offset * offset) as f32 / (2.0 * sigma * sigma)).exp())
        .collect();
    let sum: f32 = weights.iter().sum();
    weights.into_iter().map(|w| w / sum).collect()
}

/// 1D convolution along `step` (`(1, 0)` = rows, `(0, 1)` = columns). The
/// column pass adds whole weighted rows, so it reads the memory in order.
fn convolve(
    plane: &[f32],
    width: usize,
    height: usize,
    kernel: &[f32],
    step: (usize, usize),
) -> Vec<f32> {
    let radius = (kernel.len() / 2) as isize;
    let clamp = |value: isize, len: usize| value.clamp(0, len as isize - 1) as usize;
    let mut out = vec![0.0; plane.len()];
    if step.0 == 1 {
        for (row, out_row) in plane.chunks_exact(width).zip(out.chunks_exact_mut(width)) {
            for (x, value) in out_row.iter_mut().enumerate() {
                *value = kernel
                    .iter()
                    .enumerate()
                    .map(|(k, weight)| weight * row[clamp(x as isize + k as isize - radius, width)])
                    .sum();
            }
        }
    } else {
        for (y, out_row) in out.chunks_exact_mut(width).enumerate() {
            for (k, weight) in kernel.iter().enumerate() {
                let source = clamp(y as isize + k as isize - radius, height);
                let row = &plane[source * width..(source + 1) * width];
                out_row
                    .iter_mut()
                    .zip(row)
                    .for_each(|(o, &v)| *o += weight * v);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proxy_downscales_to_the_long_side() {
        let scan = LinearImage::try_new(40, 20, vec![0.5; 40 * 20 * 3]).unwrap();
        let proxy = Proxy::new(&scan, 10, 1.5);
        assert_eq!((proxy.width(), proxy.height()), (10, 5));
        assert_eq!(proxy.luminance().len(), 50);
    }

    #[test]
    fn density_of_a_flat_proxy_is_minus_log10_of_luminance() {
        let scan = LinearImage::try_new(8, 8, vec![0.01; 8 * 8 * 3]).unwrap();
        let proxy = Proxy::new(&scan, 8, 1.5);
        assert!(
            proxy
                .blurred_density()
                .iter()
                .all(|d| (d - 2.0).abs() < 1e-4)
        );
    }

    #[test]
    fn blur_keeps_the_mean_and_softens_a_step() {
        let width = 20;
        let plane: Vec<f32> = (0..width * 3)
            .map(|i| if i % width < 10 { 0.0 } else { 1.0 })
            .collect();
        let blurred = gaussian_blur(&plane, width, 1.5);
        let mean = |p: &[f32]| p.iter().sum::<f32>() / p.len() as f32;
        assert!((mean(&blurred) - mean(&plane)).abs() < 1e-5);
        assert!(
            blurred[9] > 0.2 && blurred[9] < 0.5,
            "edge value {}",
            blurred[9]
        );
    }

    #[test]
    fn luminance_uses_rec709_weights() {
        assert!((luminance([1.0, 1.0, 1.0]) - 1.0).abs() < 1e-6);
        assert!((luminance([0.0, 1.0, 0.0]) - 0.7152).abs() < 1e-6);
    }
}
