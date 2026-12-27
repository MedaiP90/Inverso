// From spektrafilm-rs, license GPL-3.0-only. See the module `film`.

// Scanning stage: density CMY → XYZ via spectral path.
//
// For each pixel:
//   1. Compute spectral density: d = cmy.r * channel_density[wl].r + cmy.g * ... + cmy.b * ...  + base_density[wl]
//   2. Transmittance: light = pow(10, -d) * illuminant[wl]
//   3. XYZ += light * cmf[wl]
//   4. XYZ /= normalization
//   5. RGB = xyz_to_rgb_matrix * XYZ

struct Params {
    width: u32,
    height: u32,
    n_wavelengths: u32,
    normalization: f32,
    xyz_to_rgb: mat3x3<f32>,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(5) var<storage, read> cmf_x: array<f32>;             // [N_WL]
@group(0) @binding(6) var<storage, read> cmf_y: array<f32>;             // [N_WL]
@group(0) @binding(7) var<storage, read> cmf_z: array<f32>;             // [N_WL]
@group(0) @binding(8) var<storage, read_write> output_rgb: array<f32>;  // [H*W*3]

@compute @workgroup_size(WORKGROUP_SIZE)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let pixel_idx = item_index(gid);
    let total_pixels = params.width * params.height;
    if pixel_idx >= total_pixels {
        return;
    }

    let base = pixel_idx * 3u;
    let cmy = vec3<f32>(density_cmy[base], density_cmy[base + 1u], density_cmy[base + 2u]);

    var xyz = vec3<f32>(0.0, 0.0, 0.0);

    for (var wl = 0u; wl < params.n_wavelengths; wl++) {
        let light = transmitted_light(cmy, wl);
        xyz.x += light * cmf_x[wl];
        xyz.y += light * cmf_y[wl];
        xyz.z += light * cmf_z[wl];
    }

    xyz /= params.normalization;

    // XYZ → RGB via matrix multiply
    let rgb = params.xyz_to_rgb * xyz;

    // No clamp here, as on the CPU: the gamut compression needs the values
    // outside 0 to 1.
    output_rgb[base] = rgb.x;
    output_rgb[base + 1u] = rgb.y;
    output_rgb[base + 2u] = rgb.z;
}
