// Residual of one polarity in units of the local noise: the smaller
// residual of the median and the morphological background (both bilinear
// upscales of the background planes), divided by `σ_w`. Same math as
// `Background::z_map` of the detector.

struct Params {
    width: u32,
    height: u32,
    background_width: u32,
    background_height: u32,
    factor: u32,
    padding_0: u32,
    // +1 for density up, -1 for density down.
    sign: f32,
    padding_1: f32,
}

@group(0) @binding(0) var<storage, read> density: array<f32>;
@group(0) @binding(1) var<storage, read> median: array<f32>;
@group(0) @binding(2) var<storage, read> morphology: array<f32>;
@group(0) @binding(3) var<storage, read> sigma: array<f32>;
@group(0) @binding(4) var<storage, read_write> result: array<f32>;
@group(0) @binding(5) var<uniform> params: Params;

fn background_value(index: u32, from_morphology: bool) -> f32 {
    if (from_morphology) {
        return morphology[index];
    }
    return median[index];
}

// Bilinear upscale of one background plane at full-resolution pixel (x, y).
fn upsampled(x: u32, y: u32, from_morphology: bool) -> f32 {
    let factor = f32(params.factor);
    let column = neighbors((f32(x) + 0.5) / factor, params.background_width);
    let row = neighbors((f32(y) + 0.5) / factor, params.background_height);
    let top = row.first * params.background_width;
    let bottom = row.second * params.background_width;
    let top_left = background_value(top + column.first, from_morphology);
    let top_right = background_value(top + column.second, from_morphology);
    let bottom_left = background_value(bottom + column.first, from_morphology);
    let bottom_right = background_value(bottom + column.second, from_morphology);
    let upper = top_left + (top_right - top_left) * column.weight;
    let lower = bottom_left + (bottom_right - bottom_left) * column.weight;
    return upper + (lower - upper) * row.weight;
}

@compute @workgroup_size(16, 16)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= params.width || id.y >= params.height) {
        return;
    }
    let index = id.y * params.width + id.x;
    let value = density[index];
    let median_residual = params.sign * (value - upsampled(id.x, id.y, false));
    let morphology_residual = params.sign * (value - upsampled(id.x, id.y, true));
    result[index] = min(median_residual, morphology_residual) / sigma[index];
}
