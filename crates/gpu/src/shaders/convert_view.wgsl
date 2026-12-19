// Conversion of one tile of the frame view: from the linear scan texture
// to the first level of the display texture. `params` has the tile size.

@group(0) @binding(0) var scan: texture_2d<f32>;
@group(0) @binding(3) var display: texture_storage_2d<rgba16float, write>;

@compute @workgroup_size(16, 16)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= params.width || id.y >= params.height) {
        return;
    }
    let encoded = converted(textureLoad(scan, id.xy, 0).rgb);
    textureStore(display, id.xy, vec4(encoded, 1.0));
}
