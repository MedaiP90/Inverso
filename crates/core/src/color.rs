//! Color math: 3x3 matrices, standard color spaces, and transfer curves.
//!
//! Pure functions, so the CPU pipeline and the export use the same values.

use std::ops::Mul;

/// 3x3 color matrix, row-major. Multiply a column vector: `out = m * rgb`.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Matrix3(pub [[f32; 3]; 3]);

impl Matrix3 {
    /// The identity matrix.
    pub const IDENTITY: Self = Self([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]);

    /// Makes a matrix that scales each channel by its value in `scale`.
    pub fn diagonal(scale: [f32; 3]) -> Self {
        let [r, g, b] = scale;
        Self([[r, 0.0, 0.0], [0.0, g, 0.0], [0.0, 0.0, b]])
    }

    /// Multiplies the column vector `v` by this matrix.
    pub fn apply(&self, v: [f32; 3]) -> [f32; 3] {
        self.0
            .map(|row| row[0] * v[0] + row[1] * v[1] + row[2] * v[2])
    }
}

impl Mul for Matrix3 {
    type Output = Self;

    /// Matrix product: `(a * b).apply(v) == a.apply(b.apply(v))`.
    fn mul(self, rhs: Self) -> Self {
        Self(std::array::from_fn(|row| {
            std::array::from_fn(|col| (0..3).map(|k| self.0[row][k] * rhs.0[k][col]).sum())
        }))
    }
}

/// Linear sRGB primaries to CIE XYZ with a D65 white (IEC 61966-2-1).
#[rustfmt::skip]
pub const SRGB_TO_XYZ: Matrix3 = Matrix3([
    [0.412_456_4, 0.357_576_1, 0.180_437_5],
    [0.212_672_9, 0.715_152_2, 0.072_175_0],
    [0.019_333_9, 0.119_192, 0.950_304_1],
]);

/// Bradford chromatic adaptation from a D50 white to a D65 white.
///
/// ICC profiles give their colorants for D50. The pipeline uses D65.
#[rustfmt::skip]
pub const BRADFORD_D50_TO_D65: Matrix3 = Matrix3([
    [ 0.955_576_6, -0.023_039_3, 0.063_163_6],
    [-0.028_289_5,  1.009_941_6, 0.021_007_7],
    [ 0.012_298_2, -0.020_483_0, 1.329_909_8],
]);

/// D65 white point in XYZ, with Y = 1.
pub const D65_WHITE: [f32; 3] = [0.950_47, 1.0, 1.088_83];

/// D50 white point in XYZ, with Y = 1 (the ICC connection space white).
pub const D50_WHITE: [f32; 3] = [0.964_22, 1.0, 0.825_21];

/// Converts an sRGB-encoded value (0.0–1.0) to linear light.
pub fn srgb_decode(encoded: f32) -> f32 {
    if encoded <= 0.040_45 {
        encoded / 12.92
    } else {
        ((encoded + 0.055) / 1.055).powf(2.4)
    }
}

/// Converts a linear value (0.0–1.0) to the sRGB encoding.
pub fn srgb_encode(linear: f32) -> f32 {
    if linear <= 0.003_130_8 {
        linear * 12.92
    } else {
        1.055 * linear.powf(1.0 / 2.4) - 0.055
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_close(got: [f32; 3], want: [f32; 3], tolerance: f32) {
        for (g, w) in got.iter().zip(want) {
            assert!((g - w).abs() < tolerance, "{got:?} is not {want:?}");
        }
    }

    #[test]
    fn srgb_round_trip_error_is_below_1e_5() {
        let worst = (0..=10_000)
            .map(|i| i as f32 / 10_000.0)
            .map(|v| {
                (srgb_encode(srgb_decode(v)) - v)
                    .abs()
                    .max((srgb_decode(srgb_encode(v)) - v).abs())
            })
            .fold(0.0, f32::max);
        assert!(worst < 1e-5, "worst round trip error is {worst}");
    }

    #[test]
    fn srgb_decode_matches_known_values() {
        assert_eq!(srgb_decode(0.0), 0.0);
        assert!((srgb_decode(1.0) - 1.0).abs() < 1e-6);
        assert!((srgb_decode(0.5) - 0.214_041).abs() < 1e-5);
    }

    #[test]
    fn srgb_white_maps_to_d65_white() {
        assert_close(SRGB_TO_XYZ.apply([1.0; 3]), D65_WHITE, 1e-4);
    }

    #[test]
    fn bradford_maps_d50_white_to_d65_white() {
        assert_close(BRADFORD_D50_TO_D65.apply(D50_WHITE), D65_WHITE, 1e-4);
    }

    #[test]
    fn product_applies_right_matrix_first() {
        let scale = Matrix3::diagonal([2.0, 3.0, 4.0]);
        let v = [1.0, 0.5, 0.25];
        assert_close(
            (SRGB_TO_XYZ * scale).apply(v),
            SRGB_TO_XYZ.apply(scale.apply(v)),
            1e-6,
        );
        assert_eq!(Matrix3::IDENTITY * scale, scale);
    }
}
