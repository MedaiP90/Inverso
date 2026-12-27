// From spektrafilm-rs, license GPL-3.0-only. See the module `film`.

// In-place log10 transform: data[i] = log10(max(data[i], 0) + 1e-10), as on the CPU.
// Used between the Hanatos2025 (raw) and density-curve interp stages.

struct Params {
    n_pixels: u32,
    _pad: vec3<u32>,
}

fn convert(pixel: vec3<f32>) -> vec3<f32> {
    return log(max(pixel, vec3<f32>(0.0)) + 1e-10) * (1.0 / log(10.0));
}
