// Copy of a shifted window of a plane: result(x, y) is `scale` times
// source(x + offset_x, y + offset_y), or `fill` where that pixel is outside
// the source. The octagon filter uses it to add and remove a neutral
// border, and to change the sign of the density.

struct Params {
    width: u32,
    height: u32,
    source_width: u32,
    source_height: u32,
    offset_x: i32,
    offset_y: i32,
    scale: f32,
    fill: f32,
}

@group(0) @binding(0) var<storage, read> source: array<f32>;
@group(0) @binding(1) var<storage, read_write> result: array<f32>;
@group(0) @binding(2) var<uniform> params: Params;

@compute @workgroup_size(16, 16)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= params.width || id.y >= params.height) {
        return;
    }
    let x = i32(id.x) + params.offset_x;
    let y = i32(id.y) + params.offset_y;
    let inside = x >= 0 && y >= 0 && x < i32(params.source_width) && y < i32(params.source_height);
    var value = params.fill;
    if (inside) {
        value = params.scale * source[u32(y) * params.source_width + u32(x)];
    }
    result[id.y * params.width + id.x] = value;
}
