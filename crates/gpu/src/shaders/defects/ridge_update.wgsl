// Adds one Hessian scale to the best line response of both polarities:
// the ridge strength of the polarity times the blob factor, divided by the
// noise of the scale and by `σ_w`.

struct Params {
    width: u32,
    height: u32,
    scale_squared: f32,
    noise_level: f32,
}

@group(0) @binding(0) var<storage, read> smoothed: array<f32>;
@group(0) @binding(1) var<storage, read> sigma: array<f32>;
@group(0) @binding(2) var<storage, read_write> best_up: array<f32>;
@group(0) @binding(3) var<storage, read_write> best_down: array<f32>;
@group(0) @binding(4) var<uniform> params: Params;

@compute @workgroup_size(16, 16)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= params.width || id.y >= params.height) {
        return;
    }
    let index = id.y * params.width + id.x;
    let eigen = eigenvalues(id.x, id.y);
    let strength = params.scale_squared * eigen.y;
    let shape = blob_factor(eigen);
    let unit = params.noise_level * sigma[index];
    // A line of high density has a negative strength.
    let up = max(-strength, 0.0) * shape / unit;
    let down = max(strength, 0.0) * shape / unit;
    best_up[index] = max(best_up[index], up);
    best_down[index] = max(best_down[index], down);
}
