// Conversion of one pixel of a cropped scan to the final image:
// 1. Negative (color or B&W): density with the film base, normalized
//    between the end points. Slide: linear levels, display-encoded.
// 2. The tone curve, from the look-up table of the core crate.
// 3. Camera RGB to linear output RGB, clip, output transfer function.
// Same math as `convert` of the engine and `OutputTransform::render`.

const MODE_GRAY: u32 = 1u;
const MODE_SLIDE: u32 = 2u;

// log10(x) = log2(x) * log10(2): WGSL has no log10.
const LOG10_2: f32 = 0.30102999566;

struct ConversionParams {
    width: u32,
    height: u32,
    mode: u32,
    // Exposure gain of a slide scan; 1.0 for a negative.
    slide_gain: f32,
    film_base: vec4<f32>,
    // Density start of a negative, or linear black of a slide.
    start: vec4<f32>,
    // Density span of a negative, or level divisor of a slide.
    divisor: vec4<f32>,
    // Weights of the camera channels in the gray value of a B&W negative.
    gray_weights: vec4<f32>,
    // Rows of the camera RGB to linear output RGB matrix.
    camera_to_output: array<vec4<f32>, 3>,
    // Output transfer function: 1/gamma, scale, offset, slope.
    output_curve: vec4<f32>,
    min_transmission: f32,
    // Linear value where the output transfer function stops being linear.
    output_cut: f32,
}

@group(0) @binding(1) var<storage, read> curve: array<f32>;
@group(0) @binding(2) var<uniform> params: ConversionParams;

fn srgb_encode(linear: vec3<f32>) -> vec3<f32> {
    let low = linear * 12.92;
    let high = 1.055 * pow(linear, vec3(1.0 / 2.4)) - 0.055;
    return select(high, low, linear <= vec3(0.0031308));
}

// The output transfer function, as `TransferCurve::encode` of the core crate.
fn output_encode(linear: vec3<f32>) -> vec3<f32> {
    let curve = params.output_curve;
    let low = linear * curve.w;
    let high = curve.y * pow(linear, vec3(curve.x)) - curve.z;
    return select(high, low, linear <= vec3(params.output_cut));
}

fn srgb_decode(encoded: vec3<f32>) -> vec3<f32> {
    let low = encoded / 12.92;
    let high = pow((encoded + 0.055) / 1.055, vec3(2.4));
    return select(high, low, encoded <= vec3(0.04045));
}

// The tone curve at `x`, clamped to 0.0-1.0, with linear interpolation
// between the table entries, as `ToneLut::apply`.
fn tone(x: f32) -> f32 {
    let last = arrayLength(&curve) - 1u;
    let position = clamp(x, 0.0, 1.0) * f32(last);
    let index = min(u32(position), last - 1u);
    let weight = position - f32(index);
    return curve[index] + (curve[index + 1u] - curve[index]) * weight;
}

fn weighted_sum(weights: vec3<f32>, rgb: vec3<f32>) -> f32 {
    return weights.x * rgb.x + weights.y * rgb.y + weights.z * rgb.z;
}

// Values of the scan between its end points, before the tone curve.
fn normalized(scan: vec3<f32>) -> vec3<f32> {
    if (params.mode == MODE_SLIDE) {
        let level = (scan * params.slide_gain - params.start.xyz) / params.divisor.xyz;
        return srgb_encode(level);
    }
    var rgb = scan;
    if (params.mode == MODE_GRAY) {
        rgb = vec3(weighted_sum(params.gray_weights.xyz, scan));
    }
    let transmission = max(rgb / params.film_base.xyz, vec3(params.min_transmission));
    let density = -log2(transmission) * LOG10_2;
    return (density - params.start.xyz) / params.divisor.xyz;
}

// The encoded output color of one linear camera RGB pixel of the scan.
fn converted(scan: vec3<f32>) -> vec3<f32> {
    let levels = normalized(scan);
    let toned = vec3(tone(levels.x), tone(levels.y), tone(levels.z));
    let linear = srgb_decode(toned);
    let output = vec3(
        weighted_sum(params.camera_to_output[0].xyz, linear),
        weighted_sum(params.camera_to_output[1].xyz, linear),
        weighted_sum(params.camera_to_output[2].xyz, linear),
    );
    return output_encode(clamp(output, vec3(0.0), vec3(1.0)));
}
