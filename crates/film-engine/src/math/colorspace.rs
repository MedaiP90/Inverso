/// Color space conversion matrices and utilities.
///
/// All matrices are row-major: output[i] = dot(matrix[i], input).
/// Source: IEC 61966-2-1 (sRGB), ICC profiles, CIE standards.
use crate::math::Error;
use crate::math::matrix::{matrix_product, matrix_vector_product};

/// sRGB → CIE XYZ (D65), assuming linear input.
/// Matches Python colour-science 4-digit precision for exact parity.
pub const SRGB_TO_XYZ_F64: [[f64; 3]; 3] = [
    [0.4124, 0.3576, 0.1805],
    [0.2126, 0.7152, 0.0722],
    [0.0193, 0.1192, 0.9505],
];
// The 4-decimal ROMM RGB values, as in colour-science. Values with more
// decimals from other sources do not agree with Python.
pub const PROPHOTO_TO_XYZ_F64: [[f64; 3]; 3] = [
    [0.7977, 0.1352, 0.0313],
    [0.2880, 0.7119, 0.0001],
    [0.0, 0.0, 0.8249],
];

/// f64 XYZ → RGB matrices (inverses of the *_TO_XYZ_F64 matrices),
/// matching colour-science exactly. colour-science stores the sRGB
/// matrix at the IEC 61966-2-1 standard 4-decimal precision — using
/// the high-precision inverse here produces ~1e-5 of drift in the
/// scan stage.
pub const XYZ_TO_SRGB_F64: [[f64; 3]; 3] = [
    [3.2406, -1.5372, -0.4986],
    [-0.9689, 1.8758, 0.0415],
    [0.0557, -0.204, 1.057],
];
pub const XYZ_TO_PROPHOTO_F64: [[f64; 3]; 3] = [
    [1.346, -0.2556, -0.0511],
    [-0.5446, 1.5082, 0.0205],
    [0.0, 0.0, 1.2123],
];
/// Convert xy chromaticity to XYZ (Y=1) in f64.
pub fn xy_to_xyz_f64(x: f64, y: f64) -> [f64; 3] {
    if y <= 0.0 {
        return [0.0, 1.0, 0.0];
    }
    [x / y, 1.0, (1.0 - x - y) / y]
}

/// Chromatic adaptation in full f64 precision, returning f64 matrix.
pub fn chromatic_adaptation_matrix_f64(src_white: [f64; 3], dst_white: [f64; 3]) -> [[f64; 3]; 3] {
    const FWD: [[f64; 3]; 3] = [
        [0.7328, 0.4296, -0.1624],
        [-0.7036, 1.6975, 0.0061],
        [0.003, 0.0136, 0.9834],
    ];
    const INV: [[f64; 3]; 3] = [
        [1.096123820835514, -0.278869000218287, 0.182745179382773],
        [0.454369041975359, 0.473533154307412, 0.072097803717229],
        [-0.009627608738429, -0.005698031216113, 1.015325639954543],
    ];
    von_kries(src_white, dst_white, &FWD, &INV)
}

/// Cone matrix `M16` of CIECAM16: XYZ → cone response.
pub const CAT16: [[f64; 3]; 3] = [
    [0.401288, 0.650173, -0.051461],
    [-0.250268, 1.204414, 0.045854],
    [-0.002079, 0.048952, 0.953127],
];

/// Inverse of [`CAT16`].
pub const CAT16_INVERSE: [[f64; 3]; 3] = [
    [1.8620678550872327, -1.0112546305316843, 0.14918677544445175],
    [
        0.3875265432361372,
        0.6214474419314753,
        -0.008973985167612516,
    ],
    [
        -0.015841498849333863,
        -0.03412293802851557,
        1.0499644368778496,
    ],
];

/// CAT16 (Li et al. 2017) von Kries chromatic adaptation. Same form as
/// `chromatic_adaptation_matrix_f64` (CAT02) but with the cone
/// matrix [`CAT16`], which avoids CAT02's cone-primary instabilities around
/// blue/violet. Matches colour-science's
/// `matrix_chromatic_adaptation_VonKries(..., transform="CAT16")`.
pub fn chromatic_adaptation_matrix_cat16_f64(
    src_white: [f64; 3],
    dst_white: [f64; 3],
) -> [[f64; 3]; 3] {
    von_kries(src_white, dst_white, &CAT16, &CAT16_INVERSE)
}

/// Shared von Kries adaptation: `inv · diag(dst_lms/src_lms) · fwd`, where
/// `fwd`/`inv` are the cone matrix and its inverse for the chosen transform.
fn von_kries(
    src_white: [f64; 3],
    dst_white: [f64; 3],
    fwd: &[[f64; 3]; 3],
    inv: &[[f64; 3]; 3],
) -> [[f64; 3]; 3] {
    let src_lms = matrix_vector_product(fwd, src_white);
    let dst_lms = matrix_vector_product(fwd, dst_white);
    let gain = [
        dst_lms[0] / src_lms[0],
        dst_lms[1] / src_lms[1],
        dst_lms[2] / src_lms[2],
    ];

    let scaled_inv = inv.map(|row| [row[0] * gain[0], row[1] * gain[1], row[2] * gain[2]]);
    matrix_product(&scaled_inv, fwd)
}

pub const DISPLAY_P3_TO_XYZ_F64: [[f64; 3]; 3] = [
    [0.486570948648216, 0.2656676931690931, 0.1982172852343625],
    [0.2289745640697487, 0.6917385218365064, 0.079286914093745],
    [
        -3.9720755169334855e-17,
        0.04511338185890264,
        1.0439443689009757,
    ],
];
pub const XYZ_TO_DISPLAY_P3_F64: [[f64; 3]; 3] = [
    [2.4934969119414263, -0.9313836179191245, -0.4027107844507171],
    [
        -0.8294889695615748,
        1.7626640603183463,
        0.023624685841943605,
    ],
    [
        0.035845830243784474,
        -0.07617238926804183,
        0.9568845240076874,
    ],
];
pub const ADOBE_RGB_TO_XYZ_F64: [[f64; 3]; 3] = [
    [0.57667, 0.18556, 0.18823],
    [0.29734, 0.62736, 0.07529],
    [0.02703, 0.07069, 0.99134],
];
pub const XYZ_TO_ADOBE_RGB_F64: [[f64; 3]; 3] = [
    [2.04159, -0.56501, -0.34473],
    [-0.96924, 1.87597, 0.04156],
    [0.01344, -0.11836, 1.01517],
];

/// An RGB color space that the pipeline can read and write.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ColorSpace {
    Srgb,
    DisplayP3,
    AdobeRgb,
    ProPhotoRgb,
}

/// Find a color space by its name in colour-science.
///
/// # Errors
///
/// Returns an error that contains `name` if the color space is unknown. A
/// different color space would give wrong colors with no message.
pub fn find_color_space(name: &str) -> Result<ColorSpace, Error> {
    match name {
        "sRGB" => Ok(ColorSpace::Srgb),
        "Display P3" => Ok(ColorSpace::DisplayP3),
        "Adobe RGB (1998)" => Ok(ColorSpace::AdobeRgb),
        "ProPhoto RGB" => Ok(ColorSpace::ProPhotoRgb),
        _ => Err(Error::UnknownColorSpace {
            name: name.to_owned(),
        }),
    }
}

impl ColorSpace {
    /// Linear RGB → XYZ matrix, relative to the native white point.
    pub fn rgb_to_xyz(self) -> [[f64; 3]; 3] {
        match self {
            Self::Srgb => SRGB_TO_XYZ_F64,
            Self::DisplayP3 => DISPLAY_P3_TO_XYZ_F64,
            Self::AdobeRgb => ADOBE_RGB_TO_XYZ_F64,
            Self::ProPhotoRgb => PROPHOTO_TO_XYZ_F64,
        }
    }

    /// XYZ → linear RGB matrix. The stored matrices are rounded, so this is
    /// not the exact inverse of `rgb_to_xyz`.
    pub fn xyz_to_rgb(self) -> [[f64; 3]; 3] {
        match self {
            Self::Srgb => XYZ_TO_SRGB_F64,
            Self::DisplayP3 => XYZ_TO_DISPLAY_P3_F64,
            Self::AdobeRgb => XYZ_TO_ADOBE_RGB_F64,
            Self::ProPhotoRgb => XYZ_TO_PROPHOTO_F64,
        }
    }

    /// Native white point as XYZ at Y=1, from the xy values of colour-science.
    pub fn white_xyz(self) -> [f64; 3] {
        match self {
            Self::Srgb | Self::DisplayP3 | Self::AdobeRgb => xy_to_xyz_f64(0.3127, 0.329),
            Self::ProPhotoRgb => xy_to_xyz_f64(0.3457, 0.3585),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const COLOR_SPACE_NAMES: [&str; 4] = ["sRGB", "Display P3", "Adobe RGB (1998)", "ProPhoto RGB"];
    /// The stored matrices are rounded: to 4 decimals for sRGB and ProPhoto RGB,
    /// and to 5 decimals for Adobe RGB. So their products are not exact. The
    /// largest error is 2.7e-4, for the white of ProPhoto RGB.
    const ROUNDED_MATRIX_TOLERANCE: f64 = 5e-4;

    #[test]
    fn unknown_color_space_gives_an_error_with_the_name() {
        let error = find_color_space("candle").unwrap_err();
        assert!(
            matches!(&error, Error::UnknownColorSpace { name } if name == "candle"),
            "{error}"
        );
    }

    #[test]
    fn matrix_times_its_inverse_is_near_identity() {
        for name in COLOR_SPACE_NAMES {
            let space = find_color_space(name).unwrap();
            let product = matrix_product(&space.xyz_to_rgb(), &space.rgb_to_xyz());
            for (i, row) in product.iter().enumerate() {
                for (j, value) in row.iter().enumerate() {
                    let expected = if i == j { 1.0 } else { 0.0 };
                    assert!(
                        (value - expected).abs() < ROUNDED_MATRIX_TOLERANCE,
                        "{name} [{i}][{j}]: {value}"
                    );
                }
            }
        }
    }

    #[test]
    fn white_point_gives_equal_rgb_values() {
        for name in COLOR_SPACE_NAMES {
            let space = find_color_space(name).unwrap();
            let white = space.white_xyz();
            for row in space.xyz_to_rgb() {
                let value: f64 = (0..3).map(|k| row[k] * white[k]).sum();
                assert!(
                    (value - 1.0).abs() < ROUNDED_MATRIX_TOLERANCE,
                    "{name}: {value}"
                );
            }
        }
    }

    /// CAT16 adaptation matches colour-science's
    /// `matrix_chromatic_adaptation_VonKries(transform="CAT16")` for the
    /// ProPhoto-white → D55 case used by the input projection.
    #[test]
    fn cat16_matches_colour() {
        let src = [0.9642956764295677, 1.0, 0.8251046025104605]; // ProPhoto white
        let dst = [0.9567982961086806, 1.0, 0.9213965001151279]; // D55
        let got = chromatic_adaptation_matrix_cat16_f64(src, dst);
        let want = [
            [
                0.9955740273098072,
                -0.016544957254590615,
                0.01613798204777648,
            ],
            [
                -0.0022206862456965637,
                1.0026392099167525,
                -0.0006033317106774956,
            ],
            [
                -0.00013585839424725028,
                0.0054854466982645,
                1.1102132484680078,
            ],
        ];
        for i in 0..3 {
            for j in 0..3 {
                assert!(
                    (got[i][j] - want[i][j]).abs() < 1e-12,
                    "[{i}][{j}] got {} want {}",
                    got[i][j],
                    want[i][j]
                );
            }
        }
    }

    #[test]
    fn test_identity_adaptation() {
        let d65 = ColorSpace::Srgb.white_xyz();
        let m = chromatic_adaptation_matrix_f64(d65, d65);
        for (i, row) in m.iter().enumerate() {
            for (j, value) in row.iter().enumerate() {
                let expected = if i == j { 1.0 } else { 0.0 };
                assert!(
                    (value - expected).abs() < 1e-4,
                    "identity adaptation [{i}][{j}]: expected {expected}, got {value}"
                );
            }
        }
    }
}
