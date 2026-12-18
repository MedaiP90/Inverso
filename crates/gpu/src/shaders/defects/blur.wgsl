// One direction of a separable Gaussian blur; the edges repeat the outer
// pixels. Same sum order as `gaussian_blur` of the detector.

struct Params {
    width: u32,
    height: u32,
    radius: i32,
    // 1: along the columns, 0: along the rows.
    vertical: u32,
}

@group(0) @binding(0) var<storage, read> source: array<f32>;
@group(0) @binding(1) var<storage, read_write> result: array<f32>;
@group(0) @binding(2) var<storage, read> weights: array<f32>;
@group(0) @binding(3) var<uniform> params: Params;

@compute @workgroup_size(16, 16)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= params.width || id.y >= params.height) {
        return;
    }
    var sum = 0.0;
    for (var i = -params.radius; i <= params.radius; i++) {
        var x = i32(id.x);
        var y = i32(id.y);
        if (params.vertical == 1u) {
            y = clamp(y + i, 0, i32(params.height) - 1);
        } else {
            x = clamp(x + i, 0, i32(params.width) - 1);
        }
        sum += weights[u32(i + params.radius)] * source[u32(y) * params.width + u32(x)];
    }
    result[id.y * params.width + id.x] = sum;
}
