// Steps of the grayscale reconstruction by dilation: each step takes the
// max of the 3 × 3 neighborhood (8-connected, inside the plane), not above
// the signed density. `reach` steps flood every path of up to `reach`
// pixels.
//
// One pass runs up to `HALO` steps in shared memory: the workgroup loads
// its pixels with a border of `HALO` pixels, and after `steps` steps its own
// pixels are the same as after `steps` single passes.

const SIDE: u32 = 16u;
const HALO: u32 = 8u;
const TILE: u32 = 32u;
const CELLS: u32 = 1024u;
const PER_INVOCATION: u32 = 4u;
// Never wins a max: pixels outside the plane.
const OUTSIDE: f32 = -3.0e38;

struct Params {
    width: u32,
    height: u32,
    sign: f32,
    // At most `HALO`.
    steps: u32,
}

@group(0) @binding(0) var<storage, read> source: array<f32>;
@group(0) @binding(1) var<storage, read_write> result: array<f32>;
@group(0) @binding(2) var<storage, read> density: array<f32>;
@group(0) @binding(3) var<uniform> params: Params;

var<workgroup> level: array<f32, CELLS>;
var<workgroup> limit: array<f32, CELLS>;

// One step at tile cell `i`: the max of its 3 × 3 neighborhood (cut at
// the tile edge), not above its limit.
fn grown(i: u32) -> f32 {
    let cx = i % TILE;
    let cy = i / TILE;
    let left = select(i, i - 1u, cx > 0u);
    let right = select(i, i + 1u, cx + 1u < TILE);
    let up = select(0u, TILE, cy > 0u);
    let down = select(0u, TILE, cy + 1u < TILE);
    var best = max(max(level[left], level[i]), level[right]);
    best = max(best, max(max(level[left - up], level[i - up]), level[right - up]));
    best = max(best, max(max(level[left + down], level[i + down]), level[right + down]));
    return min(best, limit[i]);
}

@compute @workgroup_size(16, 16)
fn main(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_id) local: vec3<u32>,
    @builtin(local_invocation_index) local_index: u32,
) {
    let origin = vec2<i32>(group.xy * SIDE) - vec2(i32(HALO));
    for (var k = 0u; k < PER_INVOCATION; k++) {
        let i = local_index + k * SIDE * SIDE;
        let x = origin.x + i32(i % TILE);
        let y = origin.y + i32(i / TILE);
        if (x >= 0 && y >= 0 && x < i32(params.width) && y < i32(params.height)) {
            let index = u32(y) * params.width + u32(x);
            level[i] = source[index];
            limit[i] = params.sign * density[index];
        } else {
            level[i] = OUTSIDE;
            limit[i] = OUTSIDE;
        }
    }
    workgroupBarrier();

    let steps = min(params.steps, HALO);
    for (var step = 0u; step < steps; step++) {
        let next_0 = grown(local_index);
        let next_1 = grown(local_index + 256u);
        let next_2 = grown(local_index + 512u);
        let next_3 = grown(local_index + 768u);
        workgroupBarrier();
        level[local_index] = next_0;
        level[local_index + 256u] = next_1;
        level[local_index + 512u] = next_2;
        level[local_index + 768u] = next_3;
        workgroupBarrier();
    }

    let x = group.x * SIDE + local.x;
    let y = group.y * SIDE + local.y;
    if (x < params.width && y < params.height) {
        result[y * params.width + x] = level[(local.y + HALO) * TILE + local.x + HALO];
    }
}
