//! Last pipeline step: tone curve, then camera RGB to the output color space.

use serde::{Deserialize, Serialize};

use crate::color::{
    ADOBE_RGB_TO_XYZ, BRADFORD_D50_TO_D65, DISPLAY_P3_TO_XYZ, Matrix3, PROPHOTO_TO_XYZ_D50,
    SRGB_TO_XYZ, srgb_decode,
};
use crate::image::LinearImage;
use crate::tone_curve::ToneLut;

/// Color space of the exported image.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum OutputColorSpace {
    #[default]
    Srgb,
    DisplayP3,
    AdobeRgb,
    /// ProPhoto RGB (ROMM), with a D50 white. Its wide gamut needs 16 bits
    /// per channel: 8 bits give visible banding.
    ProPhoto,
}

impl OutputColorSpace {
    /// All spaces, in the order of a user list.
    pub const ALL: [Self; 4] = [Self::Srgb, Self::DisplayP3, Self::AdobeRgb, Self::ProPhoto];

    /// Linear RGB of this space to XYZ with a D65 white. ProPhoto is
    /// adapted from its D50 white, so RGB white stays the D65 white.
    pub fn rgb_to_xyz(self) -> Matrix3 {
        match self {
            Self::Srgb => SRGB_TO_XYZ,
            Self::DisplayP3 => DISPLAY_P3_TO_XYZ,
            Self::AdobeRgb => ADOBE_RGB_TO_XYZ,
            Self::ProPhoto => BRADFORD_D50_TO_D65 * PROPHOTO_TO_XYZ_D50,
        }
    }

    /// The transfer function of this space.
    pub fn transfer(self) -> TransferCurve {
        match self {
            // Display P3 uses the sRGB curve.
            Self::Srgb | Self::DisplayP3 => TransferCurve {
                gamma: 2.4,
                scale: 1.055,
                offset: 0.055,
                slope: 12.92,
                cut: 0.003_130_8,
            },
            // Adobe RGB (1998): a pure power curve, gamma 563/256.
            Self::AdobeRgb => TransferCurve {
                gamma: 563.0 / 256.0,
                scale: 1.0,
                offset: 0.0,
                slope: 1.0,
                cut: 0.0,
            },
            // ROMM RGB: gamma 1.8 with a linear part below 1/512.
            Self::ProPhoto => TransferCurve {
                gamma: 1.8,
                scale: 1.0,
                offset: 0.0,
                slope: 16.0,
                cut: 1.0 / 512.0,
            },
        }
    }

    /// Applies the transfer function of this space to a linear value.
    pub fn encode(self, linear: f32) -> f32 {
        self.transfer().encode(linear)
    }
}

/// A transfer function from linear light to the encoded value:
/// `slope * linear` up to `cut`, then `scale * linear^(1/gamma) - offset`.
///
/// The GPU shader and the ICC profiles of the export use the same
/// parameters, so all three give the same curve.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TransferCurve {
    pub gamma: f32,
    pub scale: f32,
    pub offset: f32,
    pub slope: f32,
    pub cut: f32,
}

impl TransferCurve {
    /// Encodes a linear value (0.0–1.0).
    pub fn encode(&self, linear: f32) -> f32 {
        if linear <= self.cut {
            self.slope * linear
        } else {
            self.scale * linear.powf(self.gamma.recip()) - self.offset
        }
    }
}

/// Converts normalized density to the encoded output image.
///
/// Order of operations:
/// 1. The tone curve, per channel, in camera RGB. The normalization balances
///    the channels, so a neutral gray has equal channel values and the curve
///    keeps it neutral. This is also the order of darktable negadoctor, and it
///    keeps the pipeline in camera RGB until the inversion is complete.
/// 2. The curve output is display-encoded: normalized density is a log scale,
///    close to perceived lightness. The sRGB decoding gives linear camera RGB,
///    so for sRGB output a neutral gray comes out with the exact curve value.
/// 3. Camera RGB → XYZ (D65) → linear output RGB, in one matrix.
/// 4. Clip to 0.0–1.0, then the output transfer function.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OutputTransform {
    camera_to_output: Matrix3,
    space: OutputColorSpace,
}

impl OutputTransform {
    /// Makes the transform for an image with the matrix `camera_to_xyz`
    /// (D65 white).
    pub fn new(camera_to_xyz: Matrix3, space: OutputColorSpace) -> Self {
        let xyz_to_output = space
            .rgb_to_xyz()
            .inverse()
            // The color space matrices are constants with full rank.
            .expect("output color space matrix is invertible");
        Self {
            camera_to_output: xyz_to_output * camera_to_xyz,
            space,
        }
    }

    /// Makes the transform for a gray image (B&W film). Equal channels are
    /// a neutral gray in every output space, so no camera matrix applies:
    /// each channel gets the curve value in the output encoding.
    pub fn gray(space: OutputColorSpace) -> Self {
        Self {
            camera_to_output: Matrix3::IDENTITY,
            space,
        }
    }

    /// Camera RGB to linear output RGB, in one matrix.
    pub fn camera_to_output(&self) -> Matrix3 {
        self.camera_to_output
    }

    /// The color space of the output.
    pub fn space(&self) -> OutputColorSpace {
        self.space
    }

    /// Converts one tone-mapped pixel (display-encoded camera RGB, 0.0–1.0)
    /// to the encoded output pixel.
    pub fn apply(&self, toned: [f32; 3]) -> [f32; 3] {
        // shortcut: per-channel clip shifts the hue of out-of-gamut colors; add gamut mapping if saturated colors look wrong.
        self.camera_to_output
            .apply(toned.map(srgb_decode))
            .map(|linear| self.space.encode(linear.clamp(0.0, 1.0)))
    }

    /// Applies the tone curve and this transform to a normalized density
    /// image. The result holds encoded output values in 0.0–1.0, not linear
    /// values: it is the final image for the export.
    pub fn render(&self, normalized: &LinearImage, curve: &ToneLut) -> LinearImage {
        normalized.map_pixels(|pixel| self.apply(pixel.map(|v| curve.apply(v))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::D65_WHITE;
    use crate::tone_curve::ToneCurve;

    /// A camera matrix with a D65 white: camera (1, 1, 1) is the D65 white,
    /// but the channels mix, unlike sRGB.
    fn camera_to_xyz() -> Matrix3 {
        #[rustfmt::skip]
        let mix = Matrix3([
            [0.8, 0.15, 0.05],
            [0.1, 0.85, 0.05],
            [0.05, 0.1, 0.85],
        ]);
        SRGB_TO_XYZ * mix
    }

    #[test]
    fn camera_white_maps_to_srgb_white() {
        let transform = OutputTransform::new(camera_to_xyz(), OutputColorSpace::Srgb);
        let white = transform.apply([1.0; 3]);
        assert!(white.iter().all(|v| (v - 1.0).abs() < 1e-4), "{white:?}");
        let xyz_to_srgb = SRGB_TO_XYZ.inverse().unwrap();
        assert!(
            xyz_to_srgb
                .apply(D65_WHITE)
                .iter()
                .all(|v| (v - 1.0).abs() < 1e-4)
        );
    }

    #[test]
    fn neutral_gray_keeps_the_curve_value() {
        let lut = ToneCurve::default().lut();
        let transform = OutputTransform::new(camera_to_xyz(), OutputColorSpace::Srgb);
        let image =
            LinearImage::try_new(3, 1, vec![0.2, 0.2, 0.2, 0.5, 0.5, 0.5, 0.9, 0.9, 0.9]).unwrap();
        let output = transform.render(&image, &lut);
        for x in 0..3 {
            let pixel = output.pixel(x, 0).unwrap();
            let want = lut.apply(image.pixel(x, 0).unwrap()[0]);
            assert!(
                pixel.iter().all(|v| (v - want).abs() < 1e-4),
                "{pixel:?} is not {want}"
            );
        }
    }

    #[test]
    fn camera_white_maps_to_white_in_every_space() {
        for space in OutputColorSpace::ALL {
            let white = OutputTransform::new(camera_to_xyz(), space).apply([1.0; 3]);
            assert!(
                white.iter().all(|v| (v - 1.0).abs() < 2e-3),
                "{space:?}: {white:?}"
            );
        }
    }

    #[test]
    fn transfer_curves_match_their_standards() {
        use crate::color::srgb_encode;
        for linear in [0.0, 0.001, 0.0031308, 0.01, 0.18, 0.5, 1.0] {
            let srgb = OutputColorSpace::Srgb.encode(linear);
            assert!((srgb - srgb_encode(linear)).abs() < 1e-6, "sRGB {linear}");
            assert_eq!(OutputColorSpace::DisplayP3.encode(linear), srgb);
            let adobe = OutputColorSpace::AdobeRgb.encode(linear);
            assert!(
                (adobe - linear.powf(256.0 / 563.0)).abs() < 1e-6,
                "Adobe {linear}"
            );
        }
        // ROMM: linear part 16x below 1/512, then gamma 1.8; the parts meet.
        let prophoto = OutputColorSpace::ProPhoto;
        assert!((prophoto.encode(0.001) - 0.016).abs() < 1e-6);
        assert!((prophoto.encode(0.5) - 0.5_f32.powf(1.0 / 1.8)).abs() < 1e-6);
        let cut: f32 = 1.0 / 512.0;
        assert!((16.0 * cut - cut.powf(1.0 / 1.8)).abs() < 2e-3);
    }

    #[test]
    fn out_of_gamut_values_are_clipped() {
        let transform = OutputTransform::new(camera_to_xyz(), OutputColorSpace::Srgb);
        let pixel = transform.apply([1.0, 0.0, 0.0]);
        assert!(pixel.iter().all(|v| (0.0..=1.0).contains(v)), "{pixel:?}");
    }
}
