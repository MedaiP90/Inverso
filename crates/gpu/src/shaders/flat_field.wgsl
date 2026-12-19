// Flat-field correction, in place: each pixel is divided by the flat-field
// map at the same relative position. Same math as `FlatField::apply`.

struct FlatFieldParams {
    width: u32,
    height: u32,
    map_width: u32,
    map_height: u32,
    // Map pixels per image pixel.
    scale_x: f32,
    scale_y: f32,
    min_divisor: f32,
    padding: f32,
}

@group(0) @binding(0) var<storage, read_write> image: array<f32>;
@group(0) @binding(1) var<storage, read> map: array<f32>;
@group(0) @binding(2) var<uniform> params: FlatFieldParams;

fn map_pixel(x: u32, y: u32) -> vec3<f32> {
    let index = pixel_index(x, y, params.map_width);
    return vec3(map[index], map[index + 1u], map[index + 2u]);
}

fn sample_map(x: f32, y: f32) -> vec3<f32> {
    let column = neighbors(x, params.map_width);
    let row = neighbors(y, params.map_height);
    return blend(
        map_pixel(column.first, row.first),
        map_pixel(column.second, row.first),
        map_pixel(column.first, row.second),
        map_pixel(column.second, row.second),
        column.weight,
        row.weight,
    );
}

@compute @workgroup_size(16, 16)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= params.width || id.y >= params.height) {
        return;
    }
    let flat = sample_map(
        (f32(id.x) + 0.5) * params.scale_x,
        (f32(id.y) + 0.5) * params.scale_y,
    );
    let divisor = max(flat, vec3(params.min_divisor));
    let index = pixel_index(id.x, id.y, params.width);
    image[index] = image[index] / divisor.x;
    image[index + 1u] = image[index + 1u] / divisor.y;
    image[index + 2u] = image[index + 2u] / divisor.z;
}
