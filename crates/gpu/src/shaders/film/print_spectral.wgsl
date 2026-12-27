// From spektrafilm-rs, license GPL-3.0-only. See the module `film`.

// Printing stage: film CMY density → print log-exposure via spectral path.
//
// For each pixel:
//   1. Spectral density from CMY + channel_density + base_density
//   2. Light transmittance = 10^(-density) * enlarger_illuminant
//   3. Raw = sum(light * print_sensitivity) per channel
//   4. Normalize by midgray factor
//   5. log10(raw)

struct Params {
    width: u32,
    height: u32,
    n_wavelengths: u32,
    normalization_factor: f32,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(5) var<storage, read> sensitivity: array<f32>;        // [N_WL*3]
@group(0) @binding(6) var<storage, read_write> output: array<f32>;       // [H*W*3]

@compute @workgroup_size(WORKGROUP_SIZE)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let pixel_idx = item_index(gid);
    let total_pixels = params.width * params.height;
    if pixel_idx >= total_pixels {
        return;
    }

    let base = pixel_idx * 3u;
    let cmy = vec3<f32>(density_cmy[base], density_cmy[base + 1u], density_cmy[base + 2u]);

    var raw = vec3<f32>(0.0, 0.0, 0.0);

    for (var wl = 0u; wl < params.n_wavelengths; wl++) {
        let cd_base = wl * 3u;
        let light = transmitted_light(cmy, wl);
        raw.x += light * sensitivity[cd_base];
        raw.y += light * sensitivity[cd_base + 1u];
        raw.z += light * sensitivity[cd_base + 2u];
    }

    raw = raw * params.normalization_factor;

    // Python: log10(np.fmax(raw, 0.0) + 1e-10)
    output[base] = log(max(raw.x, 0.0) + 1e-10) / log(10.0);
    output[base + 1u] = log(max(raw.y, 0.0) + 1e-10) / log(10.0);
    output[base + 2u] = log(max(raw.z, 0.0) + 1e-10) / log(10.0);
}
