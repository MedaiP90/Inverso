//! The sRGB transfer curve, for one `f32` value.

/// sRGB OETF (linear → gamma).
#[inline(always)]
pub fn srgb_encode(x: f32) -> f32 {
    const THRESHOLD: f32 = 0.0031308;
    if x <= THRESHOLD {
        12.92 * x
    } else {
        1.055 * x.powf(1.0 / 2.4) - 0.055
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_gives_the_values_of_the_standard() {
        for (linear, expected) in [(0.0, 0.0), (0.001, 0.01292), (0.5, 0.735357), (1.0, 1.0)] {
            let encoded = srgb_encode(linear);
            assert!(
                (encoded - expected).abs() < 1e-5,
                "{linear} gives {encoded}, expected {expected}"
            );
        }
    }
}
