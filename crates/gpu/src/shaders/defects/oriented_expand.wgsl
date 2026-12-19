// Last step of the oriented line filter: the best response of the squeezed
// plane at each pixel of the work plane, 0 in the `edge_rows` rows at the
// image edges along the axis.

struct Params {
    width: u32,
    height: u32,
    squeezed_width: u32,
    rows: u32,
    axis_step: u32,
    horizontal: u32,
    edge_rows: u32,
    padding: u32,
}

@group(0) @binding(0) var<storage, read> best: array<f32>;
@group(0) @binding(1) var<storage, read_write> result: array<f32>;
@group(0) @binding(2) var<uniform> params: Params;

@compute @workgroup_size(16, 16)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= params.width || id.y >= params.height) {
        return;
    }
    var column = id.x;
    var row = id.y;
    if (params.horizontal == 0u) {
        column = id.y;
        row = id.x;
    }
    let last_row = select(0u, params.rows - params.edge_rows, params.rows >= params.edge_rows);
    var value = 0.0;
    if (row >= params.edge_rows && row < last_row) {
        let squeezed = min(column / params.axis_step, params.squeezed_width - 1u);
        value = best[row * params.squeezed_width + squeezed];
    }
    result[id.y * params.width + id.x] = value;
}
