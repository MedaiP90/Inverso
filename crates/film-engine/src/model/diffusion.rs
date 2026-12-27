// Halation, optical diffusion, and blur effects.

use crate::backend::ComputeBackend;
use crate::math::gaussian::{exponential_filter_channel, gaussian_blur_channel};
use crate::math::image::ImageBuf;
use crate::math::spectral::MID_GRAY;
use rayon::prelude::*;

/// Apply unsharp mask to an image. `backend` provides the Gaussian blur
/// implementation (CPU rayon or wgpu compute shader).
pub fn apply_unsharp_mask(
    image: &ImageBuf,
    sigma: f32,
    amount: f32,
    backend: &dyn ComputeBackend,
) -> ImageBuf {
    if sigma <= 0.0 || amount <= 0.0 {
        return image.clone();
    }
    let blurred = backend.gaussian_blur(image, sigma);
    let amount_s = amount;
    let sharpened = image
        .data
        .par_iter()
        .zip(blurred.data.par_iter())
        .map(|(o, b)| o + amount_s * (o - b))
        .collect();
    ImageBuf::from_data(image.width, image.height, sharpened)
}

/// Apply Gaussian blur in physical units (micrometers).
pub fn apply_gaussian_blur_um(
    image: &ImageBuf,
    sigma_um: f32,
    pixel_size_um: f32,
    backend: &dyn ComputeBackend,
) -> ImageBuf {
    let sigma_px = sigma_um / pixel_size_um;
    if sigma_px > 0.0 {
        backend.gaussian_blur(image, sigma_px)
    } else {
        image.clone()
    }
}

/// Scatter and halation settings. An array has one value for each channel.
#[derive(Debug, Clone, Copy)]
pub struct Halation {
    pub scatter_amount: f64,
    pub scatter_spatial_scale: f64,
    pub scatter_core_um: [f64; 3],
    pub scatter_tail_um: [f64; 3],
    pub scatter_tail_weight: [f64; 3],
    pub halation_amount: f64,
    pub halation_spatial_scale: f64,
    pub halation_strength: [f64; 3],
    pub halation_first_sigma_um: [f64; 3],
    pub halation_n_bounces: u32,
    pub halation_bounce_decay: f64,
    pub halation_renormalize: bool,
}

/// Smallest blur width in pixels, so that a width of 0 has a valid kernel.
const MIN_SIGMA_PX: f64 = 1e-6;

/// Apply in-emulsion scatter and back-reflection halation.
///
/// Port of Python `apply_halation_um`.
///
/// Ordering: scatter → halation.
/// Scatter: energy-preserving mixture of Gaussian core + exponential tail.
/// Halation: additive multi-bounce sum of Gaussians with sqrt(k)-spaced widths.
///
/// Each width, weight, and strength is per-channel, as the length-3 arrays in
/// Python. The widths stay in f64 until the blur, which takes f32.
pub fn apply_halation_um(raw: &ImageBuf, pixel_size_um: f32, halation: &Halation) -> ImageBuf {
    let (width, height) = (raw.width, raw.height);
    let pixel_size_um = pixel_size_um as f64;
    let mut channels: [Vec<f32>; 3] = std::array::from_fn(|c| raw.extract_channel(c));

    if halation.scatter_amount > 0.0 {
        for (c, channel) in channels.iter_mut().enumerate() {
            let to_px = |width_um: f64| width_um * halation.scatter_spatial_scale / pixel_size_um;
            let core_px = to_px(halation.scatter_core_um[c]);
            let tail_px = to_px(halation.scatter_tail_um[c]);
            if core_px <= 0.0 && tail_px <= 0.0 {
                continue;
            }
            let core = gaussian_blur_channel(channel, width, height, sigma_f32(core_px));
            let tail = exponential_filter_channel(channel, width, height, sigma_f32(tail_px));
            mix_scatter(
                channel,
                &core,
                &tail,
                halation.scatter_tail_weight[c],
                halation.scatter_amount,
            );
        }
    }

    let strength = halation
        .halation_strength
        .map(|strength| strength * halation.halation_amount);
    if halation.halation_n_bounces >= 1 && strength.iter().any(|&s| s > 0.0) {
        let bounce_weights =
            bounce_weights(halation.halation_n_bounces, halation.halation_bounce_decay);
        for (c, channel) in channels.iter_mut().enumerate() {
            let first_sigma_px = halation.halation_first_sigma_um[c]
                * halation.halation_spatial_scale
                / pixel_size_um;
            if strength[c] == 0.0 || first_sigma_px <= 0.0 {
                continue;
            }
            let bounces = sum_bounces(channel, width, height, first_sigma_px, &bounce_weights);
            let strength = strength[c] as f32;
            for (value, bounce) in channel.iter_mut().zip(&bounces) {
                *value += strength * bounce;
            }
        }
        if halation.halation_renormalize {
            for (channel, strength) in channels.iter_mut().zip(strength) {
                let total = 1.0 + strength as f32;
                for value in channel {
                    *value /= total;
                }
            }
        }
    }

    let mut out = ImageBuf::new(width, height);
    for (c, channel) in channels.iter().enumerate() {
        out.write_channel(c, channel);
    }
    out
}

fn sigma_f32(sigma_px: f64) -> f32 {
    sigma_px.max(MIN_SIGMA_PX) as f32
}

/// Mix `amount` of the scattered light into `channel`.
fn mix_scatter(channel: &mut [f32], core: &[f32], tail: &[f32], tail_weight: f64, amount: f64) {
    let one = 1.0;
    let tail_weight = tail_weight as f32;
    let amount = amount as f32;
    for (value, (core, tail)) in channel.iter_mut().zip(core.iter().zip(tail)) {
        let scattered = (one - tail_weight) * core + tail_weight * tail;
        *value = (one - amount) * *value + amount * scattered;
    }
}

/// Weight of each bounce. The sum is 1.
///
/// Computed in f64, as `rho ** (k - 1)` and the normalization in Python.
fn bounce_weights(n_bounces: u32, decay: f64) -> Vec<f64> {
    let mut weights: Vec<f64> = (0..n_bounces).map(|k| decay.powi(k as i32)).collect();
    let total: f64 = weights.iter().sum();
    for weight in &mut weights {
        *weight /= total;
    }
    weights
}

/// Weighted sum of one Gaussian for each bounce. The widths grow with sqrt(k).
fn sum_bounces(
    channel: &[f32],
    width: u32,
    height: u32,
    first_sigma_px: f64,
    bounce_weights: &[f64],
) -> Vec<f32> {
    let mut sum = vec![0.0f32; channel.len()];
    for (k, &weight) in bounce_weights.iter().enumerate() {
        let sigma_px = first_sigma_px * ((k as f64) + 1.0).sqrt();
        let blurred = gaussian_blur_channel(channel, width, height, sigma_f32(sigma_px));
        let weight = weight as f32;
        for (total, value) in sum.iter_mut().zip(&blurred) {
            *total += weight * value;
        }
    }
    sum
}

/// Highlight-boost tone curve. Port of Python `boost_highlights`
/// (numba_boost_hightlights.py): reconstructs pre-clip highlight irradiance
/// before scatter/halation. Identity below `midgray·2^protect_ev`; above it
/// adds `boost_scale·(exp(a·dx) − a·dx − 1)`, normalised so the brightest
/// pixel gains exactly `2^boost_ev`. `midgray` is fixed at 0.184 (the value
/// the filming stage uses). A no-op when `boost_ev == 0`.
pub fn boost_highlights(
    image: &ImageBuf,
    boost_ev: f64,
    boost_range: f64,
    protect_ev: f64,
) -> ImageBuf {
    if boost_ev == 0.0 {
        return image.clone();
    }
    let max_raw = image
        .data
        .iter()
        .map(|&v| v as f64)
        .fold(f64::NEG_INFINITY, f64::max);
    if max_raw == 0.0 {
        return ImageBuf::new(image.width, image.height);
    }
    let raw_x0 = (MID_GRAY * 2f64.powf(protect_ev)).clamp(0.0, max_raw);
    if raw_x0 == max_raw {
        return image.clone();
    }
    let a = 28f64.powf(1.0 - boost_range);
    let x0 = raw_x0 / max_raw;
    let denom = (a * (1.0 - x0)).exp() - a * (1.0 - x0) - 1.0;
    if denom <= 0.0 {
        return image.clone();
    }
    let k = (2f64.powf(boost_ev) - 1.0) / denom;
    let inv_max_raw = 1.0 / max_raw;
    let boost_scale = k * max_raw;

    let mut out = image.clone();
    out.data.par_iter_mut().for_each(|v| {
        let xv = *v as f64;
        let nv = if xv <= raw_x0 {
            xv
        } else {
            let dx = (xv - raw_x0) * inv_max_raw;
            xv + boost_scale * ((a * dx).exp() - a * dx - 1.0)
        };
        *v = nv as f32;
    });
    out
}
