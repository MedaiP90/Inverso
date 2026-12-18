//! ICC profiles with `lcms2`: input color encodings and output profiles.

use std::path::Path;
use std::sync::OnceLock;

use inverso_core::color::{BRADFORD_D50_TO_D65, SRGB_TO_XYZ, srgb_decode};
use inverso_core::{Matrix3, OutputColorSpace};
use lcms2::{
    CIExyY, CIExyYTRIPLE, ColorSpaceSignature, Locale, MLU, Profile, Tag, TagSignature, ToneCurve,
};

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

/// D65 white of sRGB, Display P3, and Adobe RGB.
const D65_XYY: CIExyY = CIExyY {
    x: 0.3127,
    y: 0.3290,
    Y: 1.0,
};

/// D50 white of ProPhoto RGB.
const D50_XYY: CIExyY = CIExyY {
    x: 0.3457,
    y: 0.3585,
    Y: 1.0,
};

/// Red, green, and blue primaries as xy chromaticities.
fn primaries(red: [f64; 2], green: [f64; 2], blue: [f64; 2]) -> CIExyYTRIPLE {
    let xy = |[x, y]: [f64; 2]| CIExyY { x, y, Y: 1.0 };
    CIExyYTRIPLE {
        Red: xy(red),
        Green: xy(green),
        Blue: xy(blue),
    }
}

/// White point, primaries, and profile name of an output color space.
fn definition(space: OutputColorSpace) -> (CIExyY, CIExyYTRIPLE, &'static str) {
    match space {
        OutputColorSpace::Srgb => (
            D65_XYY,
            primaries([0.64, 0.33], [0.30, 0.60], [0.15, 0.06]),
            "sRGB",
        ),
        OutputColorSpace::DisplayP3 => (
            D65_XYY,
            primaries([0.680, 0.320], [0.265, 0.690], [0.150, 0.060]),
            "Display P3",
        ),
        OutputColorSpace::AdobeRgb => (
            D65_XYY,
            primaries([0.64, 0.33], [0.21, 0.71], [0.15, 0.06]),
            "Adobe RGB (1998) compatible",
        ),
        OutputColorSpace::ProPhoto => (
            D50_XYY,
            primaries([0.7347, 0.2653], [0.1596, 0.8404], [0.0366, 0.0001]),
            "ProPhoto RGB",
        ),
    }
}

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
    static CACHE: [[OnceLock<Vec<u8>>; 2]; OutputColorSpace::ALL.len()] =
        [const { [const { OnceLock::new() }, const { OnceLock::new() }] };
            OutputColorSpace::ALL.len()];
    let cache = &CACHE[space as usize][usize::from(gray)];
    if let Some(bytes) = cache.get() {
        return Ok(bytes);
    }
    let bytes = make_profile(space, gray)?.icc()?;
    Ok(cache.get_or_init(|| bytes))
}

fn make_profile(space: OutputColorSpace, gray: bool) -> Result<Profile, lcms2::Error> {
    let (white, primaries, name) = definition(space);
    let curve = transfer_curve(space)?;
    let (mut profile, name) = if gray {
        (Profile::new_gray(&white, &curve)?, format!("{name} gray"))
    } else if space == OutputColorSpace::Srgb {
        // The built-in sRGB profile is the one that other software knows best.
        return Ok(Profile::new_srgb());
    } else {
        let curves = [&curve, &curve, &curve];
        (
            Profile::new_rgb(&white, &primaries, &curves)?,
            name.to_owned(),
        )
    };
    let mut description = MLU::new(1);
    description.set_text(&name, Locale::none());
    profile.write_tag(TagSignature::ProfileDescriptionTag, Tag::MLU(&description));
    Ok(profile)
}

/// The decoding curve of a space as ICC parametric curve type 4:
/// `(a*x + b)^g` from `d` up, `c*x` below. It is the inverse of
/// [`TransferCurve::encode`](inverso_core::TransferCurve::encode).
fn transfer_curve(space: OutputColorSpace) -> Result<ToneCurve, lcms2::Error> {
    let curve = space.transfer();
    let [gamma, scale, offset, slope, cut] = [
        curve.gamma,
        curve.scale,
        curve.offset,
        curve.slope,
        curve.cut,
    ]
    .map(f64::from);
    ToneCurve::new_parametric(
        4,
        &[
            gamma,
            scale.recip(),
            offset / scale,
            slope.recip(),
            cut * slope,
        ],
    )
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    /// The embedded profile of each space describes the same colors as the
    /// core conversion: its curve inverts `encode` and its matrix is
    /// `rgb_to_xyz`. Otherwise other software would show other colors.
    #[test]
    fn output_profiles_match_the_core_color_spaces() {
        for space in OutputColorSpace::ALL {
            for gray in [false, true] {
                let icc = output_profile(space, gray).unwrap();
                let channels = if gray { 1 } else { 3 };
                let encoding = ColorEncoding::from_icc(Path::new("test"), icc, channels).unwrap();
                for linear in [0.0005, 0.01, 0.18, 0.5, 0.9] {
                    let decoded = encoding.curves[0].linearize(space.encode(linear));
                    let error = (decoded - linear).abs() / linear;
                    assert!(error < 2e-3, "{space:?} gray {gray}: {linear} -> {decoded}");
                }
                if !gray {
                    let (profile, core) = (encoding.to_xyz.0, space.rgb_to_xyz().0);
                    for (row, core_row) in profile.iter().zip(core) {
                        for (value, core_value) in row.iter().zip(core_row) {
                            assert!((value - core_value).abs() < 2e-3, "{space:?}: {profile:?}");
                        }
                    }
                }
            }
        }
    }
}
