//! From the decoded photo to the light that exposes the film.

use inverso_core::color::{D65_WHITE, PROPHOTO_TO_XYZ_D50, SRGB_TO_XYZ};
use inverso_core::{
    CHANNELS, CameraImage, Corrections, LinearImage, Matrix3, PrintSettings, downscale,
};
use inverso_film_engine::math::colorspace::{ColorSpace, chromatic_adaptation_matrix_cat16_f64};
use inverso_film_engine::params::AutoExposureMethod;
use inverso_film_engine::stages::filming::{measure_autoexposure_ev, metering_matrix};
use rayon::prelude::*;

use crate::simulation::engine_image;
use crate::{PreviewLut, PrintError};

/// Long side of the copy that the light meter reads. The meter skips pixels
/// of a larger image, and a mean of all pixels is more stable.
const METER_LONG_SIDE: usize = 256;

/// The matrix from the camera RGB of a photo to the light on the film, in
/// linear ProPhoto RGB: white balance, exposure, and color space in one step.
///
/// `auto_exposure` is the result of [`auto_exposure`] in stops.
pub fn input_matrix(
    camera_to_xyz: Matrix3,
    settings: &PrintSettings,
    auto_exposure: f32,
) -> Matrix3 {
    camera_to_prophoto(camera_to_xyz) * camera_gains(settings, auto_exposure)
}

/// The matrix from the camera RGB of a photo to the light for
/// [`PreviewLut::digital`](crate::PreviewLut::digital), with the same white
/// balance and exposure as [`input_matrix`].
pub fn digital_matrix(
    camera_to_xyz: Matrix3,
    settings: &PrintSettings,
    auto_exposure: f32,
) -> Matrix3 {
    let xyz_to_srgb = SRGB_TO_XYZ
        .inverse()
        .expect("the sRGB matrix is a constant with full rank");
    Matrix3::diagonal([PreviewLut::digital_white(); 3])
        * xyz_to_srgb
        * camera_to_xyz
        * camera_gains(settings, auto_exposure)
}

/// The white balance and the exposure, for camera RGB.
fn camera_gains(settings: &PrintSettings, auto_exposure: f32) -> Matrix3 {
    let gain = (auto_exposure + settings.exposure).exp2();
    let white_balance = Corrections {
        temperature: settings.temperature,
        tint: settings.tint,
        ..Corrections::default()
    }
    .gains();
    Matrix3::diagonal(white_balance.map(|value| value * gain))
}

/// Measures the exposure in stops that gives `photo` a normal brightness.
///
/// The result does not depend on the settings. Measure the full photo one
/// time and use the value for the preview and the export.
///
/// # Errors
///
/// Returns an error if the image is too large for the engine.
pub fn auto_exposure(photo: &CameraImage) -> Result<f32, PrintError> {
    let proxy = downscale(&photo.image, METER_LONG_SIDE);
    let light = apply_input_matrix(proxy, &camera_to_prophoto(photo.camera_to_xyz))?;
    Ok(measure_autoexposure_ev(
        &engine_image(light)?,
        &metering_matrix(ColorSpace::ProPhotoRgb),
        AutoExposureMethod::CenterWeighted,
    ))
}

/// Applies `matrix` to each pixel in place, without a second copy of a large
/// photo. A negative value gives a wrong color in the engine, so it becomes 0.
pub(crate) fn apply_input_matrix(
    image: LinearImage,
    matrix: &Matrix3,
) -> Result<LinearImage, PrintError> {
    let (width, height) = (image.width(), image.height());
    let mut data = image.into_data();
    data.par_chunks_exact_mut(CHANNELS).for_each(|pixel| {
        let light = matrix.apply([pixel[0], pixel[1], pixel[2]]);
        pixel.copy_from_slice(&light.map(|value| value.max(0.0)));
    });
    Ok(LinearImage::try_new(width, height, data)?)
}

/// Camera RGB to linear ProPhoto RGB.
///
/// The engine adapts all whites with CAT16. The Bradford adaptation of the
/// export matrices would change saturated colors by up to 12 of 255.
fn camera_to_prophoto(camera_to_xyz: Matrix3) -> Matrix3 {
    let prophoto_white = PROPHOTO_TO_XYZ_D50.apply([1.0; 3]);
    let adaptation = chromatic_adaptation_matrix_cat16_f64(
        D65_WHITE.map(f64::from),
        prophoto_white.map(f64::from),
    );
    let adaptation = Matrix3(adaptation.map(|row| row.map(|value| value as f32)));
    let xyz_to_prophoto = PROPHOTO_TO_XYZ_D50
        .inverse()
        .expect("the ProPhoto matrix is a constant with full rank");
    xyz_to_prophoto * adaptation * camera_to_xyz
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::tests::gray_photo;

    fn settings(exposure: f32, temperature: f32) -> PrintSettings {
        PrintSettings {
            exposure,
            temperature,
            ..PrintSettings::default()
        }
    }

    #[test]
    fn default_settings_keep_a_gray() {
        let matrix = input_matrix(SRGB_TO_XYZ, &PrintSettings::default(), 0.0);

        let light = matrix.apply([0.2; 3]);

        assert!(light.iter().all(|v| (v - 0.2).abs() < 1e-4), "{light:?}");
    }

    #[test]
    fn user_exposure_adds_to_the_auto_exposure() {
        let light = input_matrix(SRGB_TO_XYZ, &settings(1.0, 0.0), 2.0).apply([0.1; 3]);

        assert!((light[1] - 0.8).abs() < 1e-3, "{light:?}");
    }

    #[test]
    fn warmer_temperature_gives_more_red_and_less_blue() {
        let [red, _, blue] = input_matrix(SRGB_TO_XYZ, &settings(0.0, 1.0), 0.0).apply([0.2; 3]);

        assert!(red > 0.2 && blue < 0.2, "{red} {blue}");
    }

    #[test]
    fn negative_light_becomes_zero() {
        let image = LinearImage::try_new(1, 1, vec![-0.5, 0.5, f32::NAN]).unwrap();

        let light = apply_input_matrix(image, &Matrix3::IDENTITY).unwrap();

        assert!(light.data().iter().all(|value| *value >= 0.0), "{light:?}");
    }

    #[test]
    fn auto_exposure_moves_a_dark_gray_to_mid_gray() {
        // The meter of the engine has mid-gray at 0.184.
        let stops = auto_exposure(&gray_photo(600, 400, 0.184 / 4.0)).unwrap();

        assert!((stops - 2.0).abs() < 0.01, "{stops}");
    }

    #[test]
    fn auto_exposure_of_a_black_photo_is_zero() {
        assert_eq!(auto_exposure(&gray_photo(30, 20, 0.0)).unwrap(), 0.0);
    }
}
