// Means of the squeezed plane along the digital lines of one slope, as
// `SegmentMeans::new` of the detector. The sheared row r of column x holds
// pixel (x, r - margin + shift(x)). Two planes of `width` × `rows`: the
// mean of the `length + 1` columns left of each column (itself included),
// then the mean of the columns right of it. A mean of a segment that is
// mostly outside the image is `MISSING`. The CPU sums in `f64` with prefix
// sums; this sums the few values directly.

struct Params {
    width: u32,
    height: u32,
    rows: u32,
    margin: i32,
    length: u32,
    min_inside: f32,
    padding_0: u32,
    padding_1: u32,
}

@group(0) @binding(0) var<storage, read> squeezed: array<f32>;
@group(0) @binding(1) var<storage, read> shifts: array<i32>;
@group(0) @binding(2) var<storage, read_write> halves: array<f32>;
@group(0) @binding(3) var<uniform> params: Params;

fn segment_mean(first: u32, end: u32, row: u32) -> f32 {
    var sum = 0.0;
    var count = 0u;
    for (var x = first; x < end; x++) {
        let y = i32(row) - params.margin + shifts[x];
        if (y >= 0 && y < i32(params.height)) {
            sum += squeezed[u32(y) * params.width + x];
            count++;
        }
    }
    if (f32(count) >= params.min_inside) {
        return sum / f32(count);
    }
    return MISSING;
}

@compute @workgroup_size(16, 16)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= params.width || id.y >= params.rows) {
        return;
    }
    let first = select(0u, id.x - params.length, id.x >= params.length);
    let end = min(id.x + params.length + 1u, params.width);
    let index = id.y * params.width + id.x;
    halves[index] = segment_mean(first, id.x + 1u, id.y);
    halves[params.width * params.rows + index] = segment_mean(id.x, end, id.y);
}
