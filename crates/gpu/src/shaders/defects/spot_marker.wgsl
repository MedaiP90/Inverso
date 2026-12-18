// Marker of the lifted top-hat, in place of the erosion: the erosion plus
// the grain lift, not above the signed density.

struct Params {
    width: u32,
    height: u32,
    sign: f32,
    lift: f32,
}

@group(0) @binding(0) var<storage, read_write> eroded: array<f32>;
@group(0) @binding(1) var<storage, read> density: array<f32>;
@group(0) @binding(2) var<storage, read> sigma: array<f32>;
@group(0) @binding(3) var<uniform> params: Params;

@compute @workgroup_size(16, 16)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= params.width || id.y >= params.height) {
        return;
    }
    let index = id.y * params.width + id.x;
    eroded[index] = min(eroded[index] + params.lift * sigma[index], params.sign * density[index]);
}
