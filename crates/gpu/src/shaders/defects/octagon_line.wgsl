// One line of the octagon filter: the max (dilation) or the min (erosion)
// over the pixels at -radius..radius steps of (step_x, step_y). Pixels
// outside the plane do not count. The plane has a neutral border as wide
// as the whole octagon, as the tiles of the CPU filter, so the four lines
// one after the other give the max or min over the octagon.

struct Params {
    width: u32,
    height: u32,
    step_x: i32,
    step_y: i32,
    radius: u32,
    // 1: max, 0: min.
    take_max: u32,
    padding_0: u32,
    padding_1: u32,
}

@group(0) @binding(0) var<storage, read> source: array<f32>;
@group(0) @binding(1) var<storage, read_write> result: array<f32>;
@group(0) @binding(2) var<uniform> params: Params;

fn pick(a: f32, b: f32) -> f32 {
    if (params.take_max == 1u) {
        return max(a, b);
    }
    return min(a, b);
}

@compute @workgroup_size(16, 16)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= params.width || id.y >= params.height) {
        return;
    }
    var best = source[id.y * params.width + id.x];
    for (var t = 1; t <= i32(params.radius); t++) {
        for (var sign = -1; sign <= 1; sign += 2) {
            let x = i32(id.x) + sign * t * params.step_x;
            let y = i32(id.y) + sign * t * params.step_y;
            if (x >= 0 && y >= 0 && x < i32(params.width) && y < i32(params.height)) {
                best = pick(best, source[u32(y) * params.width + u32(x)]);
            }
        }
    }
    result[id.y * params.width + id.x] = best;
}
