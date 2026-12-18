// Conversion of an image buffer to the final image, in place.

@group(0) @binding(0) var<storage, read_write> image: array<f32>;

@compute @workgroup_size(16, 16)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= params.width || id.y >= params.height) {
        return;
    }
    let index = pixel_index(id.x, id.y, params.width);
    let encoded = converted(vec3(image[index], image[index + 1u], image[index + 2u]));
    image[index] = encoded.x;
    image[index + 1u] = encoded.y;
    image[index + 2u] = encoded.z;
}
