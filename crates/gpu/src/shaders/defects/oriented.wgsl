// Shared values of the oriented line filter passes.

// Marks a segment mean that is mostly outside the image (NaN on the CPU).
// The clipped z values are small, so a sum with this value stays large.
const MISSING: f32 = 1.0e30;

fn is_missing(sum: f32) -> bool {
    return abs(sum) > 1.0e29;
}
