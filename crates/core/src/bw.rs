//! The one channel of a black-and-white negative conversion.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::color::Matrix3;
use crate::film_base::{FilmBase, FilmBaseError};
use crate::image::{CHANNELS, LinearImage};

/// The camera value that a B&W conversion uses.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BwSource {
    /// Luminance Y of the linear camera RGB, from the camera-to-XYZ matrix.
    /// It uses all channels, so it has the least noise.
    #[default]
    Luminance,
    /// The green camera channel only.
    Green,
}

impl BwSource {
    /// Gray value of one linear camera RGB pixel.
    pub fn value(self, rgb: [f32; CHANNELS], camera_to_xyz: Matrix3) -> f32 {
        let [r, g, b] = self.weights(camera_to_xyz);
        r * rgb[0] + g * rgb[1] + b * rgb[2]
    }

    /// Weights of the camera channels in the gray value: the Y row of
    /// `camera_to_xyz` for the luminance, or only green.
    pub fn weights(self, camera_to_xyz: Matrix3) -> [f32; CHANNELS] {
        match self {
            Self::Luminance => camera_to_xyz.0[1],
            Self::Green => [0.0, 1.0, 0.0],
        }
    }

    /// The gray copy of a linear camera RGB image. All three channels get
    /// the gray value, so the shared image steps work on it unchanged.
    pub fn to_gray(self, image: &LinearImage, camera_to_xyz: Matrix3) -> LinearImage {
        image.map_pixels(|pixel| [self.value(pixel, camera_to_xyz); CHANNELS])
    }

    /// The gray film base of a film base measured in camera RGB. A gray
    /// base stays as it is.
    ///
    /// # Errors
    ///
    /// Returns an error if the gray value is not positive, for example a
    /// luminance below zero from a strong camera matrix.
    pub fn gray_base(
        self,
        base: FilmBase,
        camera_to_xyz: Matrix3,
    ) -> Result<FilmBase, FilmBaseError> {
        if base.is_gray() {
            return Ok(base);
        }
        FilmBase::try_gray(self.value(base.channels(), camera_to_xyz))
    }
}

impl fmt::Display for BwSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Luminance => "Luminance",
            Self::Green => "Green channel",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::channels::EndPoints;
    use crate::density::{DensityRange, density, normalize};
    use crate::test_utils::gradient_positive;

    /// A camera matrix whose luminance row weighs the channels unevenly.
    const CAMERA_TO_XYZ: Matrix3 = Matrix3([[0.5, 0.3, 0.15], [0.25, 0.65, 0.1], [0.05, 0.1, 0.9]]);

    /// Tinted base of a B&W film in camera RGB (for example a gray-blue
    /// base or the dye of a chromogenic film).
    const BASE_RGB: [f32; CHANNELS] = [0.7, 0.6, 0.45];

    const RANGE: DensityRange = DensityRange {
        start: 0.08,
        end: 1.6,
    };

    /// A B&W negative: the same density on all channels, so every camera
    /// channel is the base value times the same transmission.
    fn bw_negative(positive: &LinearImage) -> LinearImage {
        positive.map_channels(|c, value| {
            BASE_RGB[c] * 10f32.powf(-(RANGE.start + value * (RANGE.end - RANGE.start)))
        })
    }

    #[test]
    fn synthetic_bw_negative_gives_the_positive_back() {
        let positive = gradient_positive(60, 10);
        let negative = bw_negative(&positive);
        let base = FilmBase::try_new(BASE_RGB).unwrap();

        for source in [BwSource::Luminance, BwSource::Green] {
            let gray_base = source.gray_base(base, CAMERA_TO_XYZ).unwrap();
            let gray = source.to_gray(&negative, CAMERA_TO_XYZ);
            let restored = normalize(&density(&gray, &gray_base), &EndPoints::Gray(RANGE));

            for (value, expected) in restored.rows().flatten().zip(positive.rows().flatten()) {
                assert!(
                    (value - expected).abs() < 0.02,
                    "{source:?}: {value} vs {expected}"
                );
            }
        }
    }

    #[test]
    fn luminance_uses_the_matrix_and_green_the_channel() {
        let rgb = [0.2, 0.4, 0.8];
        let luminance = BwSource::Luminance.value(rgb, CAMERA_TO_XYZ);
        assert!(
            (luminance - (0.05 + 0.26 + 0.08)).abs() < 1e-6,
            "{luminance}"
        );
        assert_eq!(BwSource::Green.value(rgb, CAMERA_TO_XYZ), 0.4);
        let gray = BwSource::Green.to_gray(
            &LinearImage::try_new(1, 1, rgb.to_vec()).unwrap(),
            CAMERA_TO_XYZ,
        );
        assert_eq!(gray.pixel(0, 0), Some([0.4; 3]));
    }

    #[test]
    fn a_gray_base_stays_and_a_negative_luminance_is_refused() {
        let gray = FilmBase::try_gray(0.3).unwrap();
        assert_eq!(BwSource::Luminance.gray_base(gray, CAMERA_TO_XYZ), Ok(gray));
        let negative_y = Matrix3([[1.0, 0.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 0.0, 1.0]]);
        let base = FilmBase::try_new(BASE_RGB).unwrap();
        assert!(BwSource::Luminance.gray_base(base, negative_y).is_err());
    }
}
