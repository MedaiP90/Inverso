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

    /// Returns the inverse matrix, or `None` if the matrix is singular.
    ///
    /// The calculation uses `f64`, so the round trip error stays small.
    pub fn inverse(&self) -> Option<Self> {
        let m = self.0.map(|row| row.map(f64::from));
        // Cofactor (i, j) from the 2x2 minor without row i and column j.
        let cofactor = |i: usize, j: usize| {
            let (r0, r1) = ((i + 1) % 3, (i + 2) % 3);
            let (c0, c1) = ((j + 1) % 3, (j + 2) % 3);
            m[r0][c0] * m[r1][c1] - m[r0][c1] * m[r1][c0]
        };
        let determinant: f64 = (0..3).map(|j| m[0][j] * cofactor(0, j)).sum();
        if determinant.abs() < f64::EPSILON {
            return None;
        }
        // The inverse is the transposed cofactor matrix divided by the determinant.
        Some(Self(std::array::from_fn(|row| {
            std::array::from_fn(|col| (cofactor(col, row) / determinant) as f32)
        })))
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

/// Linear Display P3 primaries to CIE XYZ with a D65 white.
#[rustfmt::skip]
pub const DISPLAY_P3_TO_XYZ: Matrix3 = Matrix3([
    [0.486_632_7, 0.265_663_2, 0.198_174_2],
    [0.229_003_6, 0.691_726_7, 0.079_269_7],
    [0.0,         0.045_112_6, 1.043_717_4],
]);

/// Linear Adobe RGB (1998) primaries to CIE XYZ with a D65 white.
#[rustfmt::skip]
pub const ADOBE_RGB_TO_XYZ: Matrix3 = Matrix3([
    [0.576_730_9, 0.185_554,   0.188_185_2],
    [0.297_376_9, 0.627_349_1, 0.075_274_1],
    [0.027_034_3, 0.070_687_2, 0.991_108_5],
]);

/// Linear ProPhoto RGB (ROMM) primaries to CIE XYZ with a **D50** white.
///
/// Adapt with [`BRADFORD_D50_TO_D65`] to use it with the D65 pipeline.
#[rustfmt::skip]
pub const PROPHOTO_TO_XYZ_D50: Matrix3 = Matrix3([
    [0.797_674_9, 0.135_191_7, 0.031_353_4],
    [0.288_040_2, 0.711_874_1, 0.000_085_7],
    [0.0,         0.0,         0.825_21],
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

/// Slope and offset of the linear part of the ACEScct curve (AMPAS S-2016-001).
const ACESCCT_SLOPE: f32 = 10.540_237;
const ACESCCT_OFFSET: f32 = 0.072_905_53;
/// Linear value where the ACEScct curve changes from linear to log.
const ACESCCT_CUT: f32 = 0.007_812_5;

/// Converts a linear value to the ACEScct log curve. Unlike a pure log curve,
/// it has a value for 0 and for negative light.
pub fn acescct_encode(linear: f32) -> f32 {
    if linear <= ACESCCT_CUT {
        ACESCCT_SLOPE * linear + ACESCCT_OFFSET
    } else {
        (linear.log2() + 9.72) / 17.52
    }
}

/// Converts an ACEScct value to linear light.
pub fn acescct_decode(encoded: f32) -> f32 {
    if encoded <= ACESCCT_SLOPE * ACESCCT_CUT + ACESCCT_OFFSET {
        (encoded - ACESCCT_OFFSET) / ACESCCT_SLOPE
    } else {
        (encoded * 17.52 - 9.72).exp2()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// D50 white point in XYZ, with Y = 1 (the ICC connection space white).
    const D50_WHITE: [f32; 3] = [0.964_22, 1.0, 0.825_21];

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
    fn acescct_matches_known_values() {
        assert!((acescct_encode(0.0) - 0.072_905_5).abs() < 1e-6);
        assert!((acescct_encode(0.18) - 0.413_588_4).abs() < 1e-6);
        assert!((acescct_encode(1.0) - 0.554_794_5).abs() < 1e-6);
    }

    #[test]
    fn acescct_round_trip_keeps_dark_and_bright_values() {
        for linear in [-0.006, 0.0, 0.005, ACESCCT_CUT, 0.008, 0.18, 1.0, 7.0] {
            let round_trip = acescct_decode(acescct_encode(linear));
            assert!(
                (round_trip - linear).abs() <= 1e-5 * linear.abs().max(0.1),
                "{linear} became {round_trip}"
            );
        }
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
    fn wide_gamut_whites_map_to_their_white_points() {
        assert_close(DISPLAY_P3_TO_XYZ.apply([1.0; 3]), D65_WHITE, 1e-4);
        assert_close(ADOBE_RGB_TO_XYZ.apply([1.0; 3]), D65_WHITE, 1e-4);
        assert_close(PROPHOTO_TO_XYZ_D50.apply([1.0; 3]), D50_WHITE, 1e-4);
    }

    #[test]
    fn xyz_round_trip_error_is_below_1e_5_for_each_space() {
        let samples = [
            [1.0, 1.0, 1.0],
            [0.9, 0.1, 0.05],
            [0.02, 0.6, 0.3],
            [0.5, 0.25, 0.75],
        ];
        for to_xyz in [
            SRGB_TO_XYZ,
            DISPLAY_P3_TO_XYZ,
            ADOBE_RGB_TO_XYZ,
            PROPHOTO_TO_XYZ_D50,
        ] {
            let from_xyz = to_xyz.inverse().unwrap();
            for rgb in samples {
                assert_close(from_xyz.apply(to_xyz.apply(rgb)), rgb, 1e-5);
                assert_close(to_xyz.apply(from_xyz.apply(rgb)), rgb, 1e-5);
            }
        }
    }

    #[test]
    fn xyz_d65_white_maps_to_srgb_white() {
        let xyz_to_srgb = SRGB_TO_XYZ.inverse().unwrap();
        assert_close(xyz_to_srgb.apply(D65_WHITE), [1.0; 3], 1e-4);
    }

    #[test]
    fn inverse_of_singular_matrix_is_none() {
        assert_eq!(Matrix3::diagonal([1.0, 0.0, 1.0]).inverse(), None);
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
