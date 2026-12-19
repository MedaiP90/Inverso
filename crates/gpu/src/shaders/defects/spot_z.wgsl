// Spot response in units of the local noise, in place of the
// reconstruction: the top-hat (signed density minus the reconstruction)
// divided by `σ_w`, not above the z-map.

struct Params {
    width: u32,
    height: u32,
    sign: f32,
    padding: f32,
}

@group(0) @binding(0) var<storage, read_write> rebuilt: array<f32>;
@group(0) @binding(1) var<storage, read> density: array<f32>;
@group(0) @binding(2) var<storage, read> sigma: array<f32>;
@group(0) @binding(3) var<storage, read> z_map: array<f32>;
@group(0) @binding(4) var<uniform> params: Params;

@compute @workgroup_size(16, 16)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= params.width || id.y >= params.height) {
        return;
    }
    let index = id.y * params.width + id.x;
    let response = params.sign * density[index] - rebuilt[index];
    rebuilt[index] = min(response / sigma[index], z_map[index]);
}
