// From spektrafilm-rs, license GPL-3.0-only. See the module `film`.

// Poisson-binomial film grain on density CMY.
//
// CPU equivalent: `apply_grain_to_density` →
// `layer_particle_model`. The CPU draws a Poisson number of particles, and then
// a binomial number of them that develop. That is the same distribution as one
// Poisson number with the mean `lambda * p`, which this shader draws.
// The noise depends only on `base_seed` and on the position of the pixel.
//
// Reads `density_cmy` and writes the post-grain density back to the
// same buffer (read_write). Caller is responsible for the optional
// `grain_blur` post-pass.

struct Params {
    n_pixels: u32,
    base_seed: u32,
    n_sub_layers: u32,
    // 1 = B&W monochrome grain: all lanes share the channel-0 RNG stream,
    // producing one noise field (upstream n_channels==1 has a single
    // emulsion). 0 = independent per-channel streams (colour).
    monochrome: u32,
    density_min: vec4<f32>,            // .xyz used
    density_max: vec4<f32>,            // .xyz used (already includes density_min)
    n_particles_per_pixel: vec4<f32>,  // .xyz used (already divided by n_sub_layers)
    grain_uniformity: vec4<f32>,       // .xyz used
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var<storage, read_write> density_cmy: array<f32>;

// Above this mean, a normal distribution is close enough.
const MAX_EXACT_MEAN: f32 = 20.0;

// Poisson random number. The exact path adds the probabilities of 0, 1, 2… until
// the sum is more than a uniform random number.
fn poisson(mean: f32, rng: ptr<function, u32>) -> f32 {
    if mean > MAX_EXACT_MEAN {
        return max(0.0, round(mean + sqrt(mean) * standard_normal(rng)));
    }
    // The sum of the f32 probabilities can stay a little below 1.
    let target_sum = min(unit_f32(next_u32(rng)), 0.999999);
    var count = 0.0;
    var probability = exp(-mean);
    var sum = probability;
    while sum < target_sum && count < 100.0 {
        count += 1.0;
        probability *= mean / count;
        sum += probability;
    }
    return count;
}

@compute @workgroup_size(WORKGROUP_SIZE)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let idx = item_index(gid);
    if idx >= params.n_pixels { return; }
    let base = idx * 3u;

    let n_sl_f = f32(params.n_sub_layers);
    let n_sl = i32(params.n_sub_layers);

    for (var ch_i: i32 = 0; ch_i < 3; ch_i++) {
        let ch = u32(ch_i);
        let dmin = params.density_min[ch];
        let dmax = params.density_max[ch];
        let npp = params.n_particles_per_pixel[ch];
        let gu = params.grain_uniformity[ch];
        let od_particle = dmax / npp;

        // CPU adds density_min before grain calc, subtracts after.
        let d_in = density_cmy[base + ch] + dmin;
        let p_raw = d_in / dmax;
        let p = clamp(p_raw, 1e-6, 1.0 - 1e-6);
        let saturation = 1.0 - p * gu * (1.0 - 1e-6);
        let lambda = npp / saturation;

        var sum: f32 = 0.0;
        for (var sl: i32 = 0; sl < n_sl; sl++) {
            // Matches the CPU stream split: seed = ch + sl*10, then mix
            // with pixel index. Use SplitMix to decorrelate small ints
            // before xor-combining. Monochrome (B&W) shares channel 0's
            // stream across all lanes.
            var seed_ch = u32(ch_i);
            if params.monochrome != 0u {
                seed_ch = 0u;
            }
            let layer_seed = seed_ch + u32(sl) * 10u + params.base_seed;
            var rng = splitmix32(layer_seed) ^ splitmix32(idx);

            let developed = poisson(lambda * p, &rng);
            sum = sum + developed * od_particle * saturation;
        }

        density_cmy[base + ch] = sum / n_sl_f - dmin;
    }
}
