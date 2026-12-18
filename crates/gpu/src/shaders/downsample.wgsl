// One mipmap level of a display texture: the mean of each 2 x 2 block of
// the level above. At an odd edge, the last row or column counts twice.

@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var destination: texture_storage_2d<rgba16float, write>;

@compute @workgroup_size(16, 16)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(destination);
    if (id.x >= size.x || id.y >= size.y) {
        return;
    }
    let last = textureDimensions(source) - 1u;
    let first = min(id.xy * 2u, last);
    let second = min(id.xy * 2u + 1u, last);
    let sum = textureLoad(source, first, 0)
        + textureLoad(source, vec2(second.x, first.y), 0)
        + textureLoad(source, vec2(first.x, second.y), 0)
        + textureLoad(source, second, 0);
    textureStore(destination, id.xy, sum * 0.25);
}
