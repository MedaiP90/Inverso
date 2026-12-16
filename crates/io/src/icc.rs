//! ICC profiles with `lcms2`: input color encodings and output profiles.

use std::path::Path;
use std::sync::OnceLock;

use inverso_core::color::{BRADFORD_D50_TO_D65, SRGB_TO_XYZ, srgb_decode};
use inverso_core::{Matrix3, OutputColorSpace};
use lcms2::{CIExyY, ColorSpaceSignature, Profile, Tag, TagSignature, ToneCurve};

use crate::DecodeError;

/// Transfer curve of one channel: encoded value to linear light.
pub(crate) enum Curve {
    Srgb,
    Icc(ToneCurve),
}

impl Curve {
    pub(crate) fn linearize(&self, encoded: f32) -> f32 {
        match self {
            Self::Srgb => srgb_decode(encoded),
            Self::Icc(curve) => curve.eval(encoded),
        }
    }
}

/// How the RGB values of a file are encoded: a curve per channel, then a
/// matrix from linear RGB to XYZ (D65 white).
pub(crate) struct ColorEncoding {
    pub(crate) curves: [Curve; 3],
    pub(crate) to_xyz: Matrix3,
}

impl ColorEncoding {
    /// The sRGB encoding, for files without a profile.
    pub(crate) fn srgb() -> Self {
        Self {
            curves: [Curve::Srgb, Curve::Srgb, Curve::Srgb],
            to_xyz: SRGB_TO_XYZ,
        }
    }

    /// Reads a matrix/TRC RGB profile or a TRC gray profile.
    ///
    /// `channels` is 1 for gray data and 3 for RGB data. Gray data uses the
    /// sRGB matrix: equal RGB values give the D65 white for every matrix
    /// with that white, so the choice does not change the result.
    ///
    /// # Errors
    ///
    /// Returns an error if the profile is damaged, does not match the data,
    /// or is LUT-based.
    pub(crate) fn from_icc(path: &Path, icc: &[u8], channels: usize) -> Result<Self, DecodeError> {
        let profile = Profile::new_icc(icc).map_err(|source| DecodeError::corrupt(path, source))?;
        match (profile.color_space(), channels) {
            (ColorSpaceSignature::RgbData, 3) => Self::from_matrix_trc(path, &profile),
            (ColorSpaceSignature::GrayData, 1) => {
                let gray = tone_curve(&profile, TagSignature::GrayTRCTag).ok_or_else(|| {
                    DecodeError::unsupported_format(path, "gray ICC profile without a tone curve")
                })?;
                Ok(Self {
                    curves: [
                        Curve::Icc(gray.clone()),
                        Curve::Icc(gray.clone()),
                        Curve::Icc(gray),
                    ],
                    to_xyz: SRGB_TO_XYZ,
                })
            }
            (space, _) => Err(DecodeError::unsupported_format(
                path,
                format!("ICC profile color space {space:?} does not match {channels}-channel data"),
            )),
        }
    }

    fn from_matrix_trc(path: &Path, profile: &Profile) -> Result<Self, DecodeError> {
        let curves = [
            TagSignature::RedTRCTag,
            TagSignature::GreenTRCTag,
            TagSignature::BlueTRCTag,
        ]
        .map(|tag| tone_curve(profile, tag));
        let colorants = [
            TagSignature::RedColorantTag,
            TagSignature::GreenColorantTag,
            TagSignature::BlueColorantTag,
        ]
        .map(|tag| colorant(profile, tag));
        let ([Some(red), Some(green), Some(blue)], [Some(r), Some(g), Some(b)]) =
            (curves, colorants)
        else {
            return Err(DecodeError::unsupported_format(
                path,
                "the ICC profile is LUT-based, only matrix/TRC profiles are supported",
            ));
        };
        // The colorants are the matrix columns, adapted to the D50 white of the ICC connection space.
        let to_xyz_d50 = Matrix3([[r[0], g[0], b[0]], [r[1], g[1], b[1]], [r[2], g[2], b[2]]]);
        Ok(Self {
            curves: [Curve::Icc(red), Curve::Icc(green), Curve::Icc(blue)],
            to_xyz: BRADFORD_D50_TO_D65 * to_xyz_d50,
        })
    }
}

fn tone_curve(profile: &Profile, tag: TagSignature) -> Option<ToneCurve> {
    match profile.read_tag(tag) {
        Tag::ToneCurve(curve) => Some(curve.to_owned()),
        _ => None,
    }
}

fn colorant(profile: &Profile, tag: TagSignature) -> Option<[f32; 3]> {
    match profile.read_tag(tag) {
        Tag::CIEXYZ(xyz) => Some([xyz.X, xyz.Y, xyz.Z].map(|value| value as f32)),
        _ => None,
    }
}

/// White point of the gray output profiles: D65, the white of the output
/// color spaces.
const D65_XYY: CIExyY = CIExyY {
    x: 0.3127,
    y: 0.3290,
    Y: 1.0,
};

/// Makes one output profile.
type MakeProfile = fn() -> Result<Profile, lcms2::Error>;

/// ICC profile bytes of an output color space, made once per space: the
/// RGB profile, or with `gray` a gray profile with the same transfer curve.
///
/// # Errors
///
/// Returns the `lcms2` error if the profile cannot be made or serialized.
pub(crate) fn output_profile(
    space: OutputColorSpace,
    gray: bool,
) -> Result<&'static [u8], lcms2::Error> {
    static SRGB: OnceLock<Vec<u8>> = OnceLock::new();
    static SRGB_GRAY: OnceLock<Vec<u8>> = OnceLock::new();
    let (cache, make): (&OnceLock<Vec<u8>>, MakeProfile) = match (space, gray) {
        (OutputColorSpace::Srgb, false) => (&SRGB, || Ok(Profile::new_srgb())),
        (OutputColorSpace::Srgb, true) => (&SRGB_GRAY, srgb_gray),
    };
    if let Some(bytes) = cache.get() {
        return Ok(bytes);
    }
    let bytes = make()?.icc()?;
    Ok(cache.get_or_init(|| bytes))
}

/// Gray profile with the sRGB transfer curve (ICC parametric curve type 4).
fn srgb_gray() -> Result<Profile, lcms2::Error> {
    let curve =
        ToneCurve::new_parametric(4, &[2.4, 1.0 / 1.055, 0.055 / 1.055, 1.0 / 12.92, 0.04045])?;
    Profile::new_gray(&D65_XYY, &curve)
}
