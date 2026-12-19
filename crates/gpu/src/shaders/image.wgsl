// Shared helpers of the image shaders. An image is an array of f32 values,
// three per pixel (RGB), row by row, as in `LinearImage` of the core crate.
// The bilinear sample has the same math as `LinearImage::sample_bilinear`.

// Two neighbor pixel indices of a position on one axis, and the weight of
// the second one. The indices are clamped to 0..len.
struct Neighbors {
    first: u32,
    second: u32,
    weight: f32,
}

fn neighbors(position: f32, len: u32) -> Neighbors {
    let max_index = f32(len - 1u);
    let center = clamp(position - 0.5, 0.0, max_index);
    let first = floor(center);
    let second = min(first + 1.0, max_index);
    return Neighbors(u32(first), u32(second), center - first);
}

// Bilinear blend of four corner values, in the same order as the CPU code.
fn blend(
    top_left: vec3<f32>,
    top_right: vec3<f32>,
    bottom_left: vec3<f32>,
    bottom_right: vec3<f32>,
    fx: f32,
    fy: f32,
) -> vec3<f32> {
    let top = top_left + (top_right - top_left) * fx;
    let bottom = bottom_left + (bottom_right - bottom_left) * fx;
    return top + (bottom - top) * fy;
}

// Index of the first value of pixel (x, y) in an image of `width` pixels.
fn pixel_index(x: u32, y: u32, width: u32) -> u32 {
    return (y * width + x) * 3u;
}
