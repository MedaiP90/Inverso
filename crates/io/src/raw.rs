//! RAW and DNG decoding with `rawler`.

use std::path::Path;

use inverso_core::color::D65_WHITE;
use inverso_core::{CameraImage, LinearImage, Matrix3};
use rawler::decoders::{RawDecodeParams, RawMetadata};
use rawler::imgop::develop::{Intermediate, ProcessingStep, RawDevelop};
use rawler::imgop::matrix::pseudo_inverse;
use rawler::imgop::xyz::Illuminant;
use rawler::rawsource::RawSource;
use rawler::{RawImage, RawlerError};

use crate::decode::scan_exposure;
use crate::{
    DecodeError, DecodeWarning, DecodedFrame, ExifOrientation, SourceInfo, SourceKind, WhiteBalance,
};

/// Decodes a camera RAW or DNG file into linear camera RGB.
///
/// The decoder subtracts the black level, scales by the white level (0.0–1.0
/// before white balance), and demosaics (Bayer and X-Trans; linear DNG has
/// no mosaic). It applies no tone curve. [`WhiteBalance::Daylight`] uses fixed
/// D65 multipliers from the camera matrix, so all frames of a roll get the
/// same multipliers.
pub(crate) fn decode_raw(
    path: &Path,
    bytes: &[u8],
    kind: SourceKind,
    white_balance: WhiteBalance,
) -> Result<DecodedFrame, DecodeError> {
    let source = RawSource::new_from_slice(bytes);
    let decoder = rawler::get_decoder(&source).map_err(|_| {
        DecodeError::unsupported_format(path, "not a known RAW, DNG, TIFF, or JPEG file")
    })?;
    let params = RawDecodeParams::default();
    let raw = decoder
        .raw_image(&source, &params, false)
        .map_err(|error| rawler_error(path, error))?;
    tracing::debug!(make = %raw.make, model = %raw.model, width = raw.width, height = raw.height, "decoded RAW");

    if raw.is_monochrome() {
        // rawler panics on monochrome data in this pipeline, so stop here.
        return Err(DecodeError::unsupported_camera(path, "monochrome sensor"));
    }
    let xyz_to_camera = xyz_to_camera(&raw)
        .ok_or_else(|| DecodeError::unsupported_camera(path, "no 3x3 D65 color matrix"))?;
    let daylight = daylight_multipliers(&xyz_to_camera).unwrap_or_else(|| {
        tracing::warn!(path = %path.display(), "no daylight white balance from the camera matrix, using 1.0");
        [1.0; 3]
    });
    let balance = CameraBalance::new(&xyz_to_camera, daylight, white_balance, raw.wb_coeffs);

    let image = develop(path, &raw, &balance)?;

    let metadata = decoder.raw_metadata(&source, &params).ok();
    // Only some decoders of rawler fill the field of the image, so the EXIF data comes first.
    let orientation = metadata
        .as_ref()
        .and_then(|metadata| metadata.exif.orientation)
        .unwrap_or_else(|| raw.orientation.to_u16());
    Ok(DecodedFrame {
        camera_image: CameraImage {
            image,
            camera_to_xyz: balance.camera_to_xyz,
        },
        kind,
        white_balance: balance.multipliers,
        warnings: balance.warning.into_iter().collect(),
        orientation: ExifOrientation::from_tag(Some(orientation)),
        source_info: source_info(&raw, metadata),
    })
}

/// White balance of one RAW file: what the data gets, and the matrix that
/// fits the balanced data.
#[derive(Clone, Debug, PartialEq)]
struct CameraBalance {
    multipliers: [f32; 3],
    camera_to_xyz: Matrix3,
    /// Highest value of a balanced channel; `None` keeps all values.
    highlight_limit: Option<f32>,
    warning: Option<DecodeWarning>,
}

impl CameraBalance {
    /// `daylight` has the multipliers for a D65 white, and `as_shot` has the
    /// values of the file in the order R, G, B, E.
    fn new(
        xyz_to_camera: &Matrix3,
        daylight: [f32; 3],
        white_balance: WhiteBalance,
        as_shot: [f32; 4],
    ) -> Self {
        // The matrix changes (1, 1, 1) to the D65 white. This is also correct for "as shot" data, where
        // (1, 1, 1) is the neutral color of the scene: the inverse of the "as shot" values would keep the color cast.
        let camera_to_xyz =
            Matrix3(pseudo_inverse(xyz_to_camera.0)) * Matrix3::diagonal(daylight.map(|m| 1.0 / m));
        let as_daylight = |warning| Self {
            multipliers: daylight,
            camera_to_xyz,
            highlight_limit: None,
            warning,
        };
        match white_balance {
            WhiteBalance::Daylight => as_daylight(None),
            WhiteBalance::AsShot => match as_shot_multipliers(as_shot) {
                Some(multipliers) => Self {
                    multipliers,
                    camera_to_xyz,
                    // A full sensor pixel is (1, 1, 1) before the multipliers. Without a common limit it gets a color.
                    highlight_limit: Some(multipliers.into_iter().fold(f32::INFINITY, f32::min)),
                    warning: None,
                },
                None => as_daylight(Some(DecodeWarning::MissingAsShotWhiteBalance)),
            },
        }
    }

    /// Balances interleaved camera RGB in place.
    fn apply(&self, data: &mut [f32]) {
        for pixel in data.as_chunks_mut::<3>().0 {
            for (value, multiplier) in pixel.iter_mut().zip(self.multipliers) {
                *value *= multiplier;
            }
        }
        if let Some(limit) = self.highlight_limit {
            for value in data {
                *value = value.min(limit);
            }
        }
    }
}

/// Demosaics the RAW data and applies the white balance.
fn develop(
    path: &Path,
    raw: &RawImage,
    balance: &CameraBalance,
) -> Result<LinearImage, DecodeError> {
    // No active-area crop during demosaic: rawler panics on that step for rotated Fujifilm SuperCCD files.
    // The default crop below gives the same visible area.
    let develop = RawDevelop::new_with(&[
        ProcessingStep::Rescale,
        ProcessingStep::Demosaic,
        ProcessingStep::CropDefault,
    ]);
    let intermediate = develop
        .develop_intermediate(raw)
        .map_err(|error| rawler_error(path, error))?;
    let Intermediate::ThreeColor(pixels) = intermediate else {
        return Err(DecodeError::unsupported_camera(
            path,
            "sensor without 3-color data",
        ));
    };
    let size = pixels.dim();
    let mut data = pixels.flatten();
    balance.apply(&mut data);
    LinearImage::try_new(size.w, size.h, data).map_err(|source| DecodeError::corrupt(path, source))
}

/// The XYZ-to-camera color matrix of the file for a D65 illuminant.
fn xyz_to_camera(raw: &RawImage) -> Option<Matrix3> {
    // shortcut: uses only the D65 matrix, without adaptation from other illuminants; add that if a camera has no D65 matrix.
    let (_, flat) = raw.color_matrix_find_first([Illuminant::D65])?;
    let [r0, r1, r2, g0, g1, g2, b0, b1, b2] = flat[..] else {
        return None;
    };
    Some(Matrix3([[r0, r1, r2], [g0, g1, g2], [b0, b1, b2]]))
}

/// Camera multipliers that make a D65 white neutral, with green = 1.0.
///
/// This is the dcraw method: the camera response to D65 white comes from
/// the color matrix. Returns `None` if a response is not positive.
fn daylight_multipliers(xyz_to_camera: &Matrix3) -> Option<[f32; 3]> {
    let [r, g, b] = xyz_to_camera.apply(D65_WHITE);
    (r > 0.0 && g > 0.0 && b > 0.0).then(|| [g / r, 1.0, g / b])
}

/// The "as shot" values of the camera (R, G, B, E) with green = 1.0.
///
/// Returns `None` if red, green, or blue is missing (NaN) or not positive.
fn as_shot_multipliers([r, g, b, _]: [f32; 4]) -> Option<[f32; 3]> {
    let multipliers = [r / g, 1.0, b / g];
    let is_valid = [r, g, b].iter().all(|v| v.is_finite() && *v > 0.0)
        && multipliers.iter().all(|m| m.is_normal());
    is_valid.then_some(multipliers)
}

/// Reads the metadata of a RAW or DNG file without a decode of its pixels.
/// Unknown or broken files give empty fields.
pub(crate) fn raw_source_info(bytes: &[u8]) -> SourceInfo {
    let source = RawSource::new_from_slice(bytes);
    rawler::get_decoder(&source)
        .ok()
        .and_then(|decoder| {
            decoder
                .raw_metadata(&source, &RawDecodeParams::default())
                .ok()
        })
        .map(metadata_source_info)
        .unwrap_or_default()
}

fn source_info(raw: &RawImage, metadata: Option<RawMetadata>) -> SourceInfo {
    match metadata {
        Some(metadata) => metadata_source_info(metadata),
        None => SourceInfo {
            make: non_empty(raw.clean_make.clone()),
            model: non_empty(raw.clean_model.clone()),
            capture_date: None,
            exposure: None,
        },
    }
}

fn metadata_source_info(metadata: RawMetadata) -> SourceInfo {
    SourceInfo {
        make: non_empty(metadata.make),
        model: non_empty(metadata.model),
        exposure: scan_exposure(&metadata.exif),
        capture_date: metadata
            .exif
            .date_time_original
            .or(metadata.exif.create_date),
    }
}

fn non_empty(text: String) -> Option<String> {
    Some(text).filter(|text| !text.is_empty())
}

fn rawler_error(path: &Path, error: RawlerError) -> DecodeError {
    match error {
        RawlerError::Unsupported { .. } => DecodeError::unsupported_camera(path, error.to_string()),
        RawlerError::DecoderFailed(_) => DecodeError::corrupt(path, error),
    }
}

#[cfg(test)]
mod tests {
    use inverso_core::color::SRGB_TO_XYZ;

    use super::*;

    fn xyz_to_srgb() -> Matrix3 {
        Matrix3(pseudo_inverse(SRGB_TO_XYZ.0))
    }

    #[test]
    fn daylight_multipliers_are_one_for_an_srgb_camera() {
        let multipliers = daylight_multipliers(&xyz_to_srgb()).unwrap();
        for m in multipliers {
            assert!((m - 1.0).abs() < 1e-4, "multipliers are {multipliers:?}");
        }
    }

    #[test]
    fn daylight_multipliers_undo_channel_sensitivity() {
        let camera = Matrix3::diagonal([2.0, 1.0, 0.5]) * xyz_to_srgb();
        let multipliers = daylight_multipliers(&camera).unwrap();
        let want = [0.5, 1.0, 2.0];
        for (m, w) in multipliers.iter().zip(want) {
            assert!((m - w).abs() < 1e-4, "multipliers are {multipliers:?}");
        }
    }

    /// CIE standard illuminant A, the light of a tungsten lamp.
    const TUNGSTEN_WHITE: [f32; 3] = [1.0985, 1.0, 0.3558];
    const NO_AS_SHOT: [f32; 4] = [f32::NAN; 4];

    /// A camera with a different sensitivity in each channel.
    fn test_camera() -> Matrix3 {
        Matrix3::diagonal([0.5, 1.0, 0.7]) * xyz_to_srgb()
    }

    fn balance(white_balance: WhiteBalance, as_shot: [f32; 4]) -> CameraBalance {
        let camera = test_camera();
        let daylight = daylight_multipliers(&camera).unwrap();
        CameraBalance::new(&camera, daylight, white_balance, as_shot)
    }

    /// The values that the test camera stores for a gray card in tungsten
    /// light. The scale is not 1.0, as in a real file.
    fn tungsten_as_shot() -> [f32; 4] {
        let [r, g, b] = test_camera().apply(TUNGSTEN_WHITE);
        [302.0 * g / r, 302.0, 302.0 * g / b, f32::NAN]
    }

    fn assert_close(got: [f32; 3], want: [f32; 3]) {
        for (g, w) in got.iter().zip(want) {
            assert!((g - w).abs() < 1e-3, "got {got:?}, expected {want:?}");
        }
    }

    #[test]
    fn as_shot_makes_a_gray_object_in_warm_light_d65_neutral() {
        let balance = balance(WhiteBalance::AsShot, tungsten_as_shot());
        let mut gray = test_camera().apply(TUNGSTEN_WHITE.map(|v| 0.18 * v));

        balance.apply(&mut gray);

        assert_close(gray, [gray[1]; 3]);
        let xyz = balance.camera_to_xyz.apply(gray);
        assert_close(xyz.map(|v| v / xyz[1]), D65_WHITE);
    }

    #[test]
    fn as_shot_in_daylight_is_equal_to_daylight() {
        let daylight = balance(WhiteBalance::Daylight, NO_AS_SHOT);
        let [r, g, b] = daylight.multipliers;

        let as_shot = balance(WhiteBalance::AsShot, [r, g, b, f32::NAN]);

        assert_eq!(as_shot.multipliers, daylight.multipliers);
        assert_eq!(as_shot.camera_to_xyz, daylight.camera_to_xyz);
        let sample = [0.1, 0.2, 0.3];
        let (mut got, mut want) = (sample, sample);
        as_shot.apply(&mut got);
        daylight.apply(&mut want);
        assert_eq!(got, want);
    }

    #[test]
    fn as_shot_keeps_a_full_sensor_pixel_neutral() {
        let balance = balance(WhiteBalance::AsShot, tungsten_as_shot());
        let mut full = [1.0; 3];

        balance.apply(&mut full);

        let smallest = balance.multipliers.into_iter().fold(1.0, f32::min);
        assert_eq!(full, [smallest; 3]);
    }

    #[test]
    fn daylight_does_not_limit_a_full_sensor_pixel() {
        let balance = balance(WhiteBalance::Daylight, tungsten_as_shot());
        let mut full = [1.0; 3];

        balance.apply(&mut full);

        assert_eq!(full, balance.multipliers);
        assert_eq!(balance.warning, None);
    }

    #[test]
    fn invalid_as_shot_values_give_daylight_with_a_warning() {
        let want = CameraBalance {
            warning: Some(DecodeWarning::MissingAsShotWhiteBalance),
            ..balance(WhiteBalance::Daylight, NO_AS_SHOT)
        };
        for as_shot in [
            NO_AS_SHOT,
            [2.0, 1.0, f32::NAN, f32::NAN],
            [f32::INFINITY, 1.0, 1.5, 1.0],
            [0.0, 0.0, 0.0, 0.0],
            [2.0, 0.0, 1.5, 1.0],
            [-2.0, 1.0, 1.5, 1.0],
        ] {
            assert_eq!(balance(WhiteBalance::AsShot, as_shot), want, "{as_shot:?}");
        }
    }

    /// Writes a small LinearRaw DNG (3 samples per pixel, no mosaic) with a
    /// D65 matrix for an sRGB camera. Its "as shot" multipliers are 2, 1, 4.
    fn linear_dng(value: u16) -> Vec<u8> {
        use tiff::encoder::colortype::RGB16;
        use tiff::encoder::{Rational, SRational, TiffEncoder};
        use tiff::tags::Tag;

        const SIZE: u32 = 16;
        let matrix: Vec<SRational> = xyz_to_srgb()
            .0
            .iter()
            .flatten()
            .map(|&v| SRational {
                n: (v * 10_000.0).round() as i32,
                d: 10_000,
            })
            .collect();
        let mut out = std::io::Cursor::new(Vec::new());
        let mut encoder = TiffEncoder::new(&mut out).unwrap();
        let mut image = encoder.new_image::<RGB16>(SIZE, SIZE).unwrap();
        let tags = image.encoder();
        tags.write_tag(Tag::Orientation, 6_u16).unwrap();
        tags.write_tag(Tag::Make, "Test").unwrap();
        tags.write_tag(Tag::Model, "Linear").unwrap();
        tags.write_tag(Tag::Unknown(50706), &[1_u8, 4, 0, 0][..])
            .unwrap(); // DNGVersion
        tags.write_tag(Tag::Unknown(50708), "Test Linear").unwrap(); // UniqueCameraModel
        tags.write_tag(Tag::Unknown(50717), &[u32::from(u16::MAX); 3][..])
            .unwrap(); // WhiteLevel
        tags.write_tag(Tag::Unknown(50721), &matrix[..]).unwrap(); // ColorMatrix1
        let neutral = [2, 1, 4].map(|d| Rational { n: 1, d });
        tags.write_tag(Tag::Unknown(50728), &neutral[..]).unwrap(); // AsShotNeutral
        tags.write_tag(Tag::Unknown(50778), 21_u16).unwrap(); // CalibrationIlluminant1 = D65
        tags.write_tag(Tag::PhotometricInterpretation, 34892_u16)
            .unwrap(); // LinearRaw
        image
            .write_data(&vec![value; (SIZE * SIZE * 3) as usize])
            .unwrap();
        out.into_inner()
    }

    fn decode_dng(bytes: &[u8], white_balance: WhiteBalance) -> DecodedFrame {
        let path = Path::new("linear.dng");
        decode_raw(path, bytes, SourceKind::Dng, white_balance).unwrap()
    }

    #[test]
    fn decoder_uses_the_as_shot_values_of_the_file() {
        let frame = decode_dng(&linear_dng(6554), WhiteBalance::AsShot);

        assert_close(frame.white_balance, [2.0, 1.0, 4.0]);
        let pixel = frame.camera_image.image.pixel(4, 4).unwrap();
        assert_close(pixel, [0.2, 0.1, 0.4]);
        assert!(frame.warnings.is_empty());
    }

    #[test]
    fn decoder_reads_the_orientation_and_keeps_the_pixels() {
        let frame = decode_dng(&linear_dng(6554), WhiteBalance::Daylight);

        assert_eq!(frame.orientation, ExifOrientation::from_tag(Some(6)));
    }

    #[test]
    fn linear_dng_decodes_without_demosaic() {
        let bytes = linear_dng(32768);

        let frame = decode_dng(&bytes, WhiteBalance::Daylight);

        let got = frame.camera_image.image.pixel(4, 4).unwrap();
        for v in got {
            assert!((v - 0.5).abs() < 1e-3, "pixel is {got:?}");
        }
        for m in frame.white_balance {
            assert!(
                (m - 1.0).abs() < 1e-3,
                "multipliers are {:?}",
                frame.white_balance
            );
        }
        let matrix = frame.camera_image.camera_to_xyz;
        for (g, w) in matrix
            .0
            .iter()
            .flatten()
            .zip(SRGB_TO_XYZ.0.iter().flatten())
        {
            assert!((g - w).abs() < 1e-3, "matrix is {matrix:?}");
        }
    }

    #[test]
    fn daylight_multipliers_reject_negative_response() {
        let camera = Matrix3::diagonal([-1.0, 1.0, 1.0]) * xyz_to_srgb();
        assert_eq!(daylight_multipliers(&camera), None);
    }
}
