// Rotated crop with bilinear interpolation: each output pixel samples the
// source around the crop center. Same math as `crop_rotate` of the core crate.

struct CropParams {
    source_width: u32,
    source_height: u32,
    width: u32,
    height: u32,
    center_x: f32,
    center_y: f32,
    sin: f32,
    cos: f32,
}

@group(0) @binding(0) var<storage, read> source: array<f32>;
@group(0) @binding(1) var<storage, read_write> output: array<f32>;
@group(0) @binding(2) var<uniform> params: CropParams;

fn source_pixel(x: u32, y: u32) -> vec3<f32> {
    let index = pixel_index(x, y, params.source_width);
    return vec3(source[index], source[index + 1u], source[index + 2u]);
}

fn sample_source(x: f32, y: f32) -> vec3<f32> {
    let column = neighbors(x, params.source_width);
    let row = neighbors(y, params.source_height);
    return blend(
        source_pixel(column.first, row.first),
        source_pixel(column.second, row.first),
        source_pixel(column.first, row.second),
        source_pixel(column.second, row.second),
        column.weight,
        row.weight,
    );
}

@compute @workgroup_size(16, 16)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= params.width || id.y >= params.height) {
        return;
    }
    let local_x = f32(id.x) + 0.5 - f32(params.width) / 2.0;
    let local_y = f32(id.y) + 0.5 - f32(params.height) / 2.0;
    let value = sample_source(
        params.center_x + local_x * params.cos - local_y * params.sin,
        params.center_y + local_x * params.sin + local_y * params.cos,
    );
    let index = pixel_index(id.x, id.y, params.width);
    output[index] = value.x;
    output[index + 1u] = value.y;
    output[index + 2u] = value.z;
}
