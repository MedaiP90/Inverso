//! Auto-exposure: measures the luminance of the image, with more weight in the center.
//!
//! Port of Python `spektrafilm/utils/autoexposure.py`.

use crate::math::colorspace::ColorSpace;
use crate::math::image::ImageBuf;
use crate::math::spectral::MID_GRAY;
use rayon::prelude::*;

/// Longest edge of the image that the meter reads, in pixels.
const MAX_PREVIEW_SIZE: usize = 256;

/// The RGB → XYZ matrix of `color_space`, in the precision of the exposure meter.
pub fn metering_matrix(color_space: ColorSpace) -> [[f32; 3]; 3] {
    color_space
        .rgb_to_xyz()
        .map(|row| row.map(|value| value as f32))
}

/// Auto-exposure compensation, Python-compatible
/// (`spektrafilm/utils/autoexposure.py`).
///
/// Python downsamples the image to ≤ 256 px on the long edge using
/// `skimage.transform.rescale(order=0)` (nearest neighbour) before
/// measuring (`small_preview`), then meters luminance Y. We mirror that — the downsample is what makes the
/// metered mean Python-parity-compatible; measuring on the full-res
/// image gives a different pixel set and shifts the resulting EV by
/// tenths of a stop.
pub fn measure_autoexposure_ev(image: &ImageBuf, rgb_to_xyz: &[[f32; 3]; 3]) -> f32 {
    let grid = downsample_luminance(image, rgb_to_xyz);
    let metered = grid.center_weighted();
    let exposure = (metered / MID_GRAY) as f32;
    if exposure <= 0.0 || exposure.is_infinite() {
        return 0.0;
    }
    let ev = -exposure.log2();
    tracing::info!(
        sw = grid.width,
        sh = grid.height,
        metered = metered,
        exposure_div_184 = exposure,
        ev = ev,
        "autoexposure"
    );
    ev
}

/// Convert `image` to luminance, with at most `MAX_PREVIEW_SIZE` pixels on the long edge.
fn downsample_luminance(image: &ImageBuf, rgb_to_xyz: &[[f32; 3]; 3]) -> LuminanceGrid {
    let source_width = image.width as usize;
    let source_height = image.height as usize;
    let max_dim = source_width.max(source_height);
    let (width, height) = if max_dim > MAX_PREVIEW_SIZE {
        let scale = (MAX_PREVIEW_SIZE as f64) / (max_dim as f64);
        let scaled = |dim: usize| ((dim as f64) * scale).round() as usize;
        (scaled(source_width), scaled(source_height))
    } else {
        (source_width, source_height)
    };
    let columns = &nearest_source_indices(width, source_width);
    let rows = nearest_source_indices(height, source_height);

    let values = rows
        .into_par_iter()
        .flat_map_iter(|row| {
            let row_offset = row * source_width * 3;
            columns.iter().map(move |column| {
                let i = row_offset + column * 3;
                (rgb_to_xyz[1][0] * image.data[i]
                    + rgb_to_xyz[1][1] * image.data[i + 1]
                    + rgb_to_xyz[1][2] * image.data[i + 2]) as f64
            })
        })
        .collect();
    LuminanceGrid {
        values,
        width,
        height,
    }
}

/// Source index of each output pixel along one axis.
///
/// skimage rounds each axis independently, so the effective per-axis scale is
/// src/out. It differs from the global scale on the short edge (e.g. 200/171 vs
/// 300/256). Sample at the pixel centre (skimage `warp` convention):
/// src = round((o + 0.5)·src/out − 0.5). Equal sizes give the same index.
fn nearest_source_indices(out_dim: usize, src_dim: usize) -> Vec<usize> {
    let axis_scale = src_dim as f64 / out_dim as f64;
    (0..out_dim)
        .map(|o| {
            let index = ((o as f64 + 0.5) * axis_scale - 0.5).round() as isize;
            index.clamp(0, src_dim as isize - 1) as usize
        })
        .collect()
}

/// The luminance that the meter reads, row-major.
struct LuminanceGrid {
    values: Vec<f64>,
    width: usize,
    height: usize,
}

impl LuminanceGrid {
    /// Normalized pixel coordinate along an axis: `(i/dim - 0.5) * (dim/maxdim)`,
    /// so the long edge spans [-0.5, 0.5] (Python `_normalized_coords`).
    fn norm_coord(&self, i: usize, dim: usize) -> f64 {
        let max_dim = self.width.max(self.height);
        (i as f64 / dim as f64 - 0.5) * (dim as f64 / max_dim as f64)
    }

    /// Each value with the square of its distance to the center.
    fn values_with_squared_radius(&self) -> impl Iterator<Item = (f64, f64)> + '_ {
        (0..self.height).flat_map(move |y| {
            let ny = self.norm_coord(y, self.height);
            (0..self.width).map(move |x| {
                let nx = self.norm_coord(x, self.width);
                (self.values[y * self.width + x], nx * nx + ny * ny)
            })
        })
    }

    /// Gaussian weight around the center.
    fn center_weighted(&self) -> f64 {
        const SIGMA: f64 = 0.2;
        let inv_2sigma2 = 1.0 / (2.0 * SIGMA * SIGMA);
        let mut weighted = 0.0;
        let mut total = 0.0;
        for (value, squared_radius) in self.values_with_squared_radius() {
            let weight = (-squared_radius * inv_2sigma2).exp();
            weighted += value * weight;
            total += weight;
        }
        weighted / total
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Deterministic synthetic image, mirrored bit-for-bit in the Python
    /// reference: a 300×200 gradient where each channel is
    /// `((x*7 + y*13 + c*29) % 100) / 100`.
    fn synthetic_image() -> ImageBuf {
        let (w, h) = (300usize, 200usize);
        let mut data = Vec::with_capacity(w * h * 3);
        for y in 0..h {
            for x in 0..w {
                for c in 0..3 {
                    let v = ((x * 7 + y * 13 + c * 29) % 100) as f64 / 100.0;
                    data.push(v as f32);
                }
            }
        }
        ImageBuf {
            width: w as u32,
            height: h as u32,
            data,
        }
    }

    /// The meter matches the upstream `measure_autoexposure_ev` with the pattern
    /// `center_weighted` (`spektrafilm/utils/autoexposure.py`) on the synthetic
    /// image, with the sRGB RGB→XYZ matrix and `apply_cctf_decoding=False`. The
    /// reference is metered on the ≤256 px `small_preview` downsample — the
    /// faithful pipeline order (downsample, then meter), which makes our
    /// nearest-edge mapping bit-exact with `skimage.transform.rescale(order=0)`.
    #[test]
    fn autoexposure_matches_python_reference() {
        const EXPECTED_EV: f64 = -1.427664142652;

        let ev = measure_autoexposure_ev(&synthetic_image(), &metering_matrix(ColorSpace::Srgb));

        assert!(
            (ev as f64 - EXPECTED_EV).abs() < 1e-5,
            "got {ev}, expected {EXPECTED_EV}"
        );
    }
}
