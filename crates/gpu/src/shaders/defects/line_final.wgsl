// Line response of one polarity, in place of the ridge response: the ridge
// response not above the z-map, or the oriented response if it is higher.
// The oriented response is 0 where a stronger oriented response of the
// other polarity is near across the axis.

struct Params {
    width: u32,
    height: u32,
    padding_0: u32,
    padding_1: u32,
}

@group(0) @binding(0) var<storage, read_write> ridge: array<f32>;
@group(0) @binding(1) var<storage, read> z_map: array<f32>;
@group(0) @binding(2) var<storage, read> oriented: array<f32>;
@group(0) @binding(3) var<storage, read> opposite_near: array<f32>;
@group(0) @binding(4) var<uniform> params: Params;

@compute @workgroup_size(16, 16)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= params.width || id.y >= params.height) {
        return;
    }
    let index = id.y * params.width + id.x;
    let own = oriented[index];
    let kept = select(own, 0.0, opposite_near[index] > own);
    ridge[index] = max(min(ridge[index], z_map[index]), kept);
}
