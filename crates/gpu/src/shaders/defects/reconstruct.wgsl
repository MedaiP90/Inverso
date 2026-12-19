// One pass of the grayscale reconstruction by dilation: each step takes
// the max of the 3 × 3 neighborhood (8-connected, inside the plane), not
// above the signed density.
//
// The workgroup loads its tile with a border of one pixel and repeats the
// steps in shared memory until no tile pixel changes. Then it writes the
// tile without its border, and sets `changed` if a pixel is not the same
// as in `source`. The host repeats the passes until a pass changes no
// pixel: then the result is the exact reconstruction, as on the CPU.

const TILE: u32 = 32u;
// The tile without its border of one pixel on each side.
const CORE: u32 = 30u;
const CELLS: u32 = 1024u;
const INVOCATIONS: u32 = 256u;
const PER_INVOCATION: u32 = 4u;
// Never wins a max: pixels outside the plane.
const OUTSIDE: f32 = -3.0e38;

struct Params {
    width: u32,
    height: u32,
    sign: f32,
    padding: u32,
}

@group(0) @binding(0) var<storage, read> source: array<f32>;
@group(0) @binding(1) var<storage, read_write> result: array<f32>;
@group(0) @binding(2) var<storage, read> density: array<f32>;
@group(0) @binding(3) var<storage, read_write> changed: atomic<u32>;
@group(0) @binding(4) var<uniform> params: Params;

var<workgroup> level: array<f32, CELLS>;
var<workgroup> limit: array<f32, CELLS>;
var<workgroup> tile_changed: atomic<u32>;
// Copy of `tile_changed` for the uniform loop condition.
var<workgroup> again: u32;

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

// The plane index of tile cell `i`, or -1 outside the plane.
fn plane_index(origin: vec2<i32>, i: u32) -> i32 {
    let x = origin.x + i32(i % TILE);
    let y = origin.y + i32(i / TILE);
    if (x >= 0 && y >= 0 && x < i32(params.width) && y < i32(params.height)) {
        return y * i32(params.width) + x;
    }
    return -1;
}

@compute @workgroup_size(16, 16)
fn main(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_index) local_index: u32,
) {
    let origin = vec2<i32>(group.xy * CORE) - vec2(1);
    for (var k = 0u; k < PER_INVOCATION; k++) {
        let i = local_index + k * INVOCATIONS;
        let index = plane_index(origin, i);
        if (index >= 0) {
            level[i] = source[index];
            limit[i] = params.sign * density[index];
        } else {
            level[i] = OUTSIDE;
            limit[i] = OUTSIDE;
        }
    }
    workgroupBarrier();

    // Ends: the levels only grow, and are never above the limits.
    loop {
        if (local_index == 0u) {
            atomicStore(&tile_changed, 0u);
        }
        var next: array<f32, PER_INVOCATION>;
        for (var k = 0u; k < PER_INVOCATION; k++) {
            next[k] = grown(local_index + k * INVOCATIONS);
        }
        workgroupBarrier();
        for (var k = 0u; k < PER_INVOCATION; k++) {
            let i = local_index + k * INVOCATIONS;
            if (next[k] != level[i]) {
                level[i] = next[k];
                atomicStore(&tile_changed, 1u);
            }
        }
        workgroupBarrier();
        if (local_index == 0u) {
            again = atomicLoad(&tile_changed);
        }
        if (workgroupUniformLoad(&again) == 0u) {
            break;
        }
    }

    var any_change = false;
    for (var k = 0u; k < PER_INVOCATION; k++) {
        let i = local_index + k * INVOCATIONS;
        let cx = i % TILE;
        let cy = i / TILE;
        let index = plane_index(origin, i);
        if (index >= 0 && cx > 0u && cy > 0u && cx <= CORE && cy <= CORE) {
            result[index] = level[i];
            any_change = any_change || level[i] != source[index];
        }
    }
    if (any_change) {
        atomicStore(&changed, 1u);
    }
}
