// Line response of one slope at each pixel of the squeezed plane, as
// `SegmentMeans::responses` of the detector: for each band width, the band
// mean minus the larger side mean, the smaller over the two halves of the
// segment, divided by the noise unit of the band width. The best value
// over the band widths updates `result`.
//
// With `raw_band` < 2 the pass writes the plain response of that band
// width (no unit, no max with 0) to `result`: the CPU measures the noise
// unit on it.

struct Params {
    width: u32,
    height: u32,
    rows: u32,
    margin: i32,
    band_0: u32,
    band_1: u32,
    side_gap: u32,
    raw_band: u32,
    // A band width with no unit (no noise samples) is off.
    use_band_0: u32,
    use_band_1: u32,
    unit_0: f32,
    unit_1: f32,
}

@group(0) @binding(0) var<storage, read> halves: array<f32>;
@group(0) @binding(1) var<storage, read> shifts: array<i32>;
@group(0) @binding(2) var<storage, read_write> result: array<f32>;
@group(0) @binding(3) var<uniform> params: Params;

// Sum of `count` rows of one half from row `first`, at column x.
fn row_sum(half: u32, x: u32, first: u32, count: u32) -> f32 {
    let offset = half * params.width * params.rows;
    var sum = halves[offset + first * params.width + x];
    for (var row = first + 1u; row < first + count; row++) {
        sum += halves[offset + row * params.width + x];
    }
    return sum;
}

// The smaller response of the two halves for the band of half width `band`
// around sheared row `row`, or 0 if the bands do not fit.
fn band_response(band: u32, x: u32, row: u32) -> f32 {
    let side_half = band / 2u;
    let side_offset = band + 1u + params.side_gap + side_half;
    let reach = side_offset + side_half;
    if (row < reach || row + reach >= params.rows) {
        return 0.0;
    }
    let line_count = 2u * band + 1u;
    let side_count = 2u * side_half + 1u;
    var lowest = 3.0e38;
    for (var half = 0u; half < 2u; half++) {
        let line = row_sum(half, x, row - band, line_count);
        let above = row_sum(half, x, row - side_offset - side_half, side_count);
        let below = row_sum(half, x, row + side_offset - side_half, side_count);
        var contrast = 0.0;
        if (!is_missing(line) && !is_missing(above) && !is_missing(below)) {
            let line_mean = line / f32(line_count);
            let side = f32(side_count);
            contrast = min(line_mean - above / side, line_mean - below / side);
        }
        lowest = min(lowest, contrast);
    }
    return lowest;
}

@compute @workgroup_size(16, 16)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= params.width || id.y >= params.height) {
        return;
    }
    let row = u32(i32(id.y) + params.margin - shifts[id.x]);
    let index = id.y * params.width + id.x;
    if (params.raw_band == 0u) {
        result[index] = band_response(params.band_0, id.x, row);
        return;
    }
    if (params.raw_band == 1u) {
        result[index] = band_response(params.band_1, id.x, row);
        return;
    }
    var value = 0.0;
    if (params.use_band_0 == 1u) {
        value = max(value, band_response(params.band_0, id.x, row) / params.unit_0);
    }
    if (params.use_band_1 == 1u) {
        value = max(value, band_response(params.band_1, id.x, row) / params.unit_1);
    }
    result[index] = max(result[index], value);
}
