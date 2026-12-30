// Stochastic grain generation.
// Poisson-binomial particle model with dye cloud blur and lognormal micro-structure.

use crate::math::gaussian::gaussian_blur;
use crate::math::image::ImageBuf;
use rayon::prelude::*;

/// A narrower grain blur has no visible effect.
pub const MIN_GRAIN_BLUR_PX: f32 = 0.4;

/// Apply the Poisson-binomial grain particle model to a single-channel density image.
///
/// Port of Python `layer_particle_model`. Density values are f32;
/// RNG sampling uses f64.
pub fn layer_particle_model(
    density: &[f32],
    density_max: f64,
    n_particles_per_pixel: f64,
    grain_uniformity: f64,
    seed: u64,
) -> Vec<f32> {
    // Inputs are f64 to match Python's `layer_particle_model` —
    // density_max/uniformity/agx-area come from JSON profiles at full
    // f64 precision in Python. Passing them as f32 in Rust truncated
    // ~7-decimal noise into `od_particle` and `saturation` which then
    // shifted every Poisson lambda by ~5e-8, producing a different
    // RNG stream and thus visibly different grain patterns.
    let dmax = density_max;
    let od_particle = dmax / n_particles_per_pixel;
    let gu = grain_uniformity;
    let npp = n_particles_per_pixel;

    // Python-bit-exact RNG: numpy's MT19937 + RandomState distribution
    // algorithms (`rk_poisson` / `rk_binomial`). Numpy's seed-to-stream
    // takes a `u32`, so truncate the 64-bit seed — for the CPU export
    // path we never need more than 24 distinct streams (3 channels × N
    // sub-layers). Iteration is single-threaded so the RNG state advances
    // in row-major order exactly like `numpy.random.RandomState(seed)
    // .poisson(lambda_array)` does internally.
    //
    // CRITICAL — match Python's call order: it does
    //   seeds = np.random.poisson(lam_array)   # whole array, then
    //   grain = np.random.binomial(seeds, p)   # whole array.
    // So the RNG must draw ALL Poisson samples first, THEN ALL Binomial
    // samples. Interleaving Poisson/Binomial per pixel (what we used to
    // do) gives a different RNG state at each draw and produces a
    // completely different grain pattern.
    let n = density.len();
    let mut rng = rand_mt::Mt::new(seed as u32);
    let mut p_arr = Vec::with_capacity(n);
    let mut sat_arr = Vec::with_capacity(n);
    for &d in density.iter() {
        let p = ((d as f64) / dmax).clamp(1e-6, 1.0 - 1e-6);
        let saturation = 1.0 - p * gu * (1.0 - 1e-6);
        p_arr.push(p);
        sat_arr.push(saturation);
    }
    let mut seeds = Vec::with_capacity(n);
    for sat in &sat_arr {
        seeds.push(crate::math::numpy_rng::rk_poisson(&mut rng, npp / sat));
    }
    let mut grain = vec![0.0f32; n];
    for (i, slot) in grain.iter_mut().enumerate() {
        let developed = crate::math::numpy_rng::rk_binomial(&mut rng, seeds[i], p_arr[i]);
        *slot = ((developed as f64) * od_particle * sat_arr[i]) as f32;
    }

    grain
}

/// Grain settings (mirrors core's `GrainParams`). An array has one value for each channel.
///
/// The values are f64, as in Python. An f32 value shifts each Poisson lambda by
/// about 5e-8, and the grain pattern is then visibly different.
#[derive(Debug, Clone, Copy)]
pub struct Grain {
    pub particle_area_um2: f64,
    pub particle_scale: [f64; 3],
    pub density_min: [f64; 3],
    pub uniformity: [f64; 3],
    /// Width of the final blur, in pixels.
    pub blur: f32,
    pub n_sub_layers: u32,
    /// One noise field for all channels, because a B&W film has one emulsion.
    pub monochrome: bool,
}

/// Apply grain to a CMY density image. `density_max` is the maximum of each density curve.
///
/// Port of Python `apply_grain_to_density`.
pub fn apply_grain_to_density(
    density_cmy: ImageBuf,
    pixel_size_um: f32,
    grain: &Grain,
    density_max: [f64; 3],
) -> ImageBuf {
    let pixel_area_um2 = (pixel_size_um as f64) * (pixel_size_um as f64);

    let (width, height) = (density_cmy.width, density_cmy.height);

    let densities: Vec<Vec<f32>> = (0..3)
        .into_par_iter()
        .map(|ch| density_cmy.extract_channel(ch))
        .collect();
    // The channels need the most memory of all steps of a print.
    drop(density_cmy);
    let channels: Vec<Vec<f32>> = densities
        .into_par_iter()
        .enumerate()
        .map(|(ch, density)| grain_channel(density, ch, pixel_area_um2, grain, density_max[ch]))
        .collect();

    let mut out = ImageBuf::new(width, height);
    for (ch, channel) in channels.iter().enumerate() {
        out.write_channel(ch, channel);
    }

    if grain.blur > MIN_GRAIN_BLUR_PX {
        out = gaussian_blur(&out, grain.blur);
    }

    out
}

/// Grain of channel `ch` with the density `density`: the mean of the sub-layers.
fn grain_channel(
    mut density: Vec<f32>,
    ch: usize,
    pixel_area_um2: f64,
    grain: &Grain,
    density_max: f64,
) -> Vec<f32> {
    let particle_area_um2 = grain.particle_area_um2 * grain.particle_scale[ch];
    let mut n_particles = pixel_area_um2 / particle_area_um2;
    if grain.n_sub_layers > 1 {
        n_particles /= grain.n_sub_layers as f64;
    }

    // Add density_min to input (kept in f32 precision)
    let density_min = grain.density_min[ch] as f32;
    for value in &mut density {
        *value += density_min;
    }

    let mut grain_sum = vec![0.0f32; density.len()];
    for sub_layer in 0..grain.n_sub_layers {
        // Monochrome: every channel draws from the RNG stream of channel 0.
        let seed_ch = if grain.monochrome { 0 } else { ch as u64 };
        let layer = layer_particle_model(
            &density,
            density_max + grain.density_min[ch],
            n_particles,
            grain.uniformity[ch],
            seed_ch + (sub_layer as u64) * 10,
        );
        for (sum, &value) in grain_sum.iter_mut().zip(&layer) {
            *sum += value;
        }
    }

    // Average sub-layers
    let scale = (1.0 / grain.n_sub_layers as f64) as f32;
    for value in &mut grain_sum {
        *value = *value * scale - density_min;
    }

    grain_sum
}
