// Bilinear upscale of a downscaled plane to the full size, times
// `multiplier`. Same math as `Plane::upsample` of the detector.

struct Params {
    source_width: u32,
    source_height: u32,
    width: u32,
    height: u32,
    factor: u32,
    padding_0: u32,
    multiplier: f32,
    padding_1: f32,
}

@group(0) @binding(0) var<storage, read> source: array<f32>;
@group(0) @binding(1) var<storage, read_write> result: array<f32>;
@group(0) @binding(2) var<uniform> params: Params;

@compute @workgroup_size(16, 16)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= params.width || id.y >= params.height) {
        return;
    }
    let factor = f32(params.factor);
    let column = neighbors((f32(id.x) + 0.5) / factor, params.source_width);
    let row = neighbors((f32(id.y) + 0.5) / factor, params.source_height);
    let top = row.first * params.source_width;
    let bottom = row.second * params.source_width;
    let upper = source[top + column.first]
        + (source[top + column.second] - source[top + column.first]) * column.weight;
    let lower = source[bottom + column.first]
        + (source[bottom + column.second] - source[bottom + column.first]) * column.weight;
    let value = upper + (lower - upper) * row.weight;
    result[id.y * params.width + id.x] = value * params.multiplier;
}
