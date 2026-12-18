// Median over a square window of `2 × radius + 1` pixels; at the edges the
// window holds only the pixels inside the plane. The upper middle value of
// an even count, as `median_filter` of the detector.
//
// The workgroup loads its pixels and their border into shared memory, as
// keys with the order of `f32::total_cmp`. Each pixel then bisects the key
// range of its window for the smallest key with more than `count / 2`
// keys at or below it: the same value as the selection of the CPU.

const SIDE: u32 = 16u;
// Largest radius; the tile holds the workgroup and its border.
const MAX_RADIUS: u32 = 12u;
const TILE: u32 = 40u;

struct Params {
    width: u32,
    height: u32,
    radius: u32,
    padding: u32,
}

@group(0) @binding(0) var<storage, read> source: array<f32>;
@group(0) @binding(1) var<storage, read_write> result: array<f32>;
@group(0) @binding(2) var<uniform> params: Params;

var<workgroup> tile: array<u32, 1600>;

// An unsigned key with the order of `f32::total_cmp`.
fn ordered_key(value: f32) -> u32 {
    let bits = bitcast<u32>(value);
    return select(bits ^ 0x80000000u, ~bits, (bits & 0x80000000u) != 0u);
}

fn value_of_key(key: u32) -> f32 {
    return bitcast<f32>(select(~key, key ^ 0x80000000u, (key & 0x80000000u) != 0u));
}

@compute @workgroup_size(16, 16)
fn main(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_id) local: vec3<u32>,
    @builtin(local_invocation_index) local_index: u32,
) {
    let radius = min(params.radius, MAX_RADIUS);
    let origin = vec2<i32>(group.xy * SIDE) - vec2(i32(radius));
    let span = SIDE + 2u * radius;
    for (var i = local_index; i < span * span; i += SIDE * SIDE) {
        let x = origin.x + i32(i % span);
        let y = origin.y + i32(i / span);
        var key = 0u;
        if (x >= 0 && y >= 0 && x < i32(params.width) && y < i32(params.height)) {
            key = ordered_key(source[u32(y) * params.width + u32(x)]);
        }
        tile[(i / span) * TILE + i % span] = key;
    }
    workgroupBarrier();

    let x = group.x * SIDE + local.x;
    let y = group.y * SIDE + local.y;
    if (x >= params.width || y >= params.height) {
        return;
    }
    // The window in plane coordinates, then in tile coordinates.
    let x0 = select(0u, x - radius, x >= radius);
    let y0 = select(0u, y - radius, y >= radius);
    let x1 = min(x + radius + 1u, params.width);
    let y1 = min(y + radius + 1u, params.height);
    let left = u32(i32(x0) - origin.x);
    let top = u32(i32(y0) - origin.y);
    let right = left + (x1 - x0);
    let bottom = top + (y1 - y0);
    let middle = ((x1 - x0) * (y1 - y0)) / 2u;

    var low = 0xffffffffu;
    var high = 0u;
    for (var wy = top; wy < bottom; wy++) {
        for (var wx = left; wx < right; wx++) {
            let key = tile[wy * TILE + wx];
            low = min(low, key);
            high = max(high, key);
        }
    }
    while (low < high) {
        let guess = low + (high - low) / 2u;
        var at_or_below = 0u;
        for (var wy = top; wy < bottom; wy++) {
            for (var wx = left; wx < right; wx++) {
                at_or_below += u32(tile[wy * TILE + wx] <= guess);
            }
        }
        if (at_or_below > middle) {
            high = guess;
        } else {
            low = guess + 1u;
        }
    }
    let median = value_of_key(low);
    result[y * params.width + x] = median;
}
