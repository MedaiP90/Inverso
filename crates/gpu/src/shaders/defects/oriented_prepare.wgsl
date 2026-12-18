// First step of the oriented line filter: the z-map clipped to ±clip,
// turned so that the film axis runs along the rows, and the mean of each
// `axis_step` columns (the last one may hold fewer). Same sum order as
// `squeeze_columns` of the detector.

struct Params {
    // The z-map at the work resolution.
    width: u32,
    height: u32,
    // The squeezed plane: rows along the film axis.
    squeezed_width: u32,
    rows: u32,
    axis_step: u32,
    // 1: the film axis is horizontal; 0: the plane is transposed.
    horizontal: u32,
    clip: f32,
    padding: f32,
}

@group(0) @binding(0) var<storage, read> z_map: array<f32>;
@group(0) @binding(1) var<storage, read_write> result: array<f32>;
@group(0) @binding(2) var<uniform> params: Params;

// The z-map at (column, row) of the plane along the axis.
fn along_axis(column: u32, row: u32) -> f32 {
    if (params.horizontal == 1u) {
        return z_map[row * params.width + column];
    }
    return z_map[column * params.width + row];
}

@compute @workgroup_size(16, 16)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= params.squeezed_width || id.y >= params.rows) {
        return;
    }
    let axis_width = select(params.height, params.width, params.horizontal == 1u);
    let first = id.x * params.axis_step;
    let end = min(first + params.axis_step, axis_width);
    var sum = 0.0;
    for (var column = first; column < end; column++) {
        sum += clamp(along_axis(column, id.y), -params.clip, params.clip);
    }
    result[id.y * params.squeezed_width + id.x] = sum / f32(end - first);
}
