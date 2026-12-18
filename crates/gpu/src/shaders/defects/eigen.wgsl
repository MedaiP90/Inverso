// Hessian eigenvalues of a smoothed plane, as `Ridge::at_scale` of the
// detector. Each shader that uses them declares `smoothed` and `params` with
// `width` and `height`.

// Frangi parameter of the blob ratio: 2 β² with β = 0.5.
const TWO_BETA_SQUARED: f32 = 0.5;

fn smooth_at(x: i32, y: i32) -> f32 {
    let cx = clamp(x, 0, i32(params.width) - 1);
    let cy = clamp(y, 0, i32(params.height) - 1);
    return smoothed[u32(cy) * params.width + u32(cx)];
}

// The eigenvalue of the smaller magnitude first, then the larger one.
fn eigenvalues(px: u32, py: u32) -> vec2<f32> {
    let x = i32(px);
    let y = i32(py);
    let center = smooth_at(x, y);
    let xx = smooth_at(x + 1, y) - 2.0 * center + smooth_at(x - 1, y);
    let yy = smooth_at(x, y + 1) - 2.0 * center + smooth_at(x, y - 1);
    let xy = (smooth_at(x + 1, y + 1) - smooth_at(x + 1, y - 1) - smooth_at(x - 1, y + 1)
        + smooth_at(x - 1, y - 1)) / 4.0;
    let mean = (xx + yy) / 2.0;
    let half_difference = (xx - yy) / 2.0;
    let root = sqrt(half_difference * half_difference + xy * xy);
    let a = mean + root;
    let b = mean - root;
    if (abs(a) >= abs(b)) {
        return vec2(b, a);
    }
    return vec2(a, b);
}

// Frangi blob factor: 1 for a line, low for a spot.
fn blob_factor(eigen: vec2<f32>) -> f32 {
    if (eigen.y == 0.0) {
        return 0.0;
    }
    let ratio = eigen.x / eigen.y;
    return exp(-(ratio * ratio) / TWO_BETA_SQUARED);
}
