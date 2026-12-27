// Digital print of one tile of the frame view: from the linear scan texture
// to the first level of the display texture, with the preview LUT of a film
// and a paper. Same math as `PreviewLut::apply` of the print crate.

struct PrintParams {
    // Rows of the matrix from camera RGB to the light on the film.
    camera_to_light: array<vec4<f32>, 3>,
    // ACEScct value of the first LUT point, and LUT points per unit.
    axis_start: f32,
    axis_scale: f32,
    // LUT points on each axis.
    points: u32,
}

@group(0) @binding(0) var scan: texture_2d<f32>;
// Encoded output colors; blue changes first, then green, then red.
@group(0) @binding(1) var<storage, read> lut: array<vec4<f32>>;
@group(0) @binding(2) var<uniform> params: PrintParams;
@group(0) @binding(3) var display: texture_storage_2d<rgba16float, write>;

// Linear value where the ACEScct curve changes from linear to log.
const ACESCCT_CUT: f32 = 0.0078125;

fn acescct_encode(linear: vec3<f32>) -> vec3<f32> {
    let low = 10.5402377 * linear + 0.072905534;
    let high = (log2(max(linear, vec3(ACESCCT_CUT))) + 9.72) / 17.52;
    return select(high, low, linear <= vec3(ACESCCT_CUT));
}

// The LUT color for `light`, with tetrahedral interpolation: a mix of 4
// points, on the way from the lowest to the highest corner of the cell.
fn printed(light: vec3<f32>) -> vec3<f32> {
    let last = params.points - 1u;
    let axis = acescct_encode(max(light, vec3(0.0)));
    let position = clamp(
        (axis - params.axis_start) * params.axis_scale,
        vec3(0.0),
        vec3(f32(last)),
    );
    let cell = min(vec3<u32>(position), vec3(last - 1u));

    // The way goes along the axis with the largest fraction first.
    var fraction = position - vec3<f32>(cell);
    var stride = vec3(params.points * params.points, params.points, 1u);
    let lowest = cell.x * stride.x + cell.y * stride.y + cell.z;
    if (fraction.x < fraction.y) {
        fraction = fraction.yxz;
        stride = stride.yxz;
    }
    if (fraction.y < fraction.z) {
        fraction = fraction.xzy;
        stride = stride.xzy;
    }
    if (fraction.x < fraction.y) {
        fraction = fraction.yxz;
        stride = stride.yxz;
    }
    let second = lowest + stride.x;
    let third = second + stride.y;
    let highest = third + stride.z;
    return lut[lowest].rgb * (1.0 - fraction.x)
        + lut[second].rgb * (fraction.x - fraction.y)
        + lut[third].rgb * (fraction.y - fraction.z)
        + lut[highest].rgb * fraction.z;
}

@compute @workgroup_size(16, 16)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(scan);
    if (id.x >= size.x || id.y >= size.y) {
        return;
    }
    let camera = textureLoad(scan, id.xy, 0).rgb;
    let light = vec3(
        dot(params.camera_to_light[0].xyz, camera),
        dot(params.camera_to_light[1].xyz, camera),
        dot(params.camera_to_light[2].xyz, camera),
    );
    textureStore(display, id.xy, vec4(printed(light), 1.0));
}
