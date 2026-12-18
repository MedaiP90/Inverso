// Mean of each `factor` × `factor` block of a plane. The blocks at the
// right and bottom edges average only the pixels that they have. Same sum
// order as `Plane::downscale` of the detector.

struct Params {
    source_width: u32,
    source_height: u32,
    width: u32,
    height: u32,
    factor: u32,
    padding_0: u32,
    padding_1: u32,
    padding_2: u32,
}

@group(0) @binding(0) var<storage, read> source: array<f32>;
@group(0) @binding(1) var<storage, read_write> result: array<f32>;
@group(0) @binding(2) var<uniform> params: Params;

@compute @workgroup_size(16, 16)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= params.width || id.y >= params.height) {
        return;
    }
    let x0 = id.x * params.factor;
    let y0 = id.y * params.factor;
    let x1 = min(x0 + params.factor, params.source_width);
    let y1 = min(y0 + params.factor, params.source_height);
    var sum = 0.0;
    for (var y = y0; y < y1; y++) {
        var row = 0.0;
        for (var x = x0; x < x1; x++) {
            row += source[y * params.source_width + x];
        }
        sum += row;
    }
    result[id.y * params.width + id.x] = sum / f32((x1 - x0) * (y1 - y0));
}
