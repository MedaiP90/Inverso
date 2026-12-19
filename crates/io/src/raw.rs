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
use crate::{DecodeError, DecodedFrame, SourceInfo, SourceKind};

/// Decodes a camera RAW or DNG file into linear camera RGB.
///
/// The decoder subtracts the black level, scales by the white level (0.0–1.0
/// before white balance), and demosaics (Bayer and X-Trans; linear DNG has
/// no mosaic). It applies no tone curve. White balance uses fixed D65
/// multipliers from the camera matrix, never the "as shot" values, so all
/// frames of a roll get the same multipliers.
pub(crate) fn decode_raw(
    path: &Path,
    bytes: &[u8],
    kind: SourceKind,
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
    let white_balance = daylight_multipliers(&xyz_to_camera).unwrap_or_else(|| {
        tracing::warn!(path = %path.display(), "no daylight white balance from the camera matrix, using 1.0");
        [1.0; 3]
    });
    // The data gets the multipliers, so the matrix must remove them again.
    let camera_to_xyz = Matrix3(pseudo_inverse(xyz_to_camera.0))
        * Matrix3::diagonal(white_balance.map(|m| 1.0 / m));

    let image = develop(path, &raw, white_balance)?;

    let metadata = decoder.raw_metadata(&source, &params).ok();
    Ok(DecodedFrame {
        camera_image: CameraImage {
            image,
            camera_to_xyz,
        },
        kind,
        white_balance,
        warnings: Vec::new(),
        source_info: source_info(&raw, metadata),
    })
}

/// Demosaics the RAW data and applies the white balance multipliers.
fn develop(
    path: &Path,
    raw: &RawImage,
    white_balance: [f32; 3],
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
    for pixel in data.as_chunks_mut::<3>().0 {
        for (value, multiplier) in pixel.iter_mut().zip(white_balance) {
            *value *= multiplier;
        }
    }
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

    /// Writes a small LinearRaw DNG (3 samples per pixel, no mosaic) with a
    /// D65 matrix for an sRGB camera.
    fn linear_dng(value: u16) -> Vec<u8> {
        use tiff::encoder::colortype::RGB16;
        use tiff::encoder::{SRational, TiffEncoder};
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
        tags.write_tag(Tag::Make, "Test").unwrap();
        tags.write_tag(Tag::Model, "Linear").unwrap();
        tags.write_tag(Tag::Unknown(50706), &[1_u8, 4, 0, 0][..])
            .unwrap(); // DNGVersion
        tags.write_tag(Tag::Unknown(50708), "Test Linear").unwrap(); // UniqueCameraModel
        tags.write_tag(Tag::Unknown(50717), &[u32::from(u16::MAX); 3][..])
            .unwrap(); // WhiteLevel
        tags.write_tag(Tag::Unknown(50721), &matrix[..]).unwrap(); // ColorMatrix1
        tags.write_tag(Tag::Unknown(50778), 21_u16).unwrap(); // CalibrationIlluminant1 = D65
        tags.write_tag(Tag::PhotometricInterpretation, 34892_u16)
            .unwrap(); // LinearRaw
        image
            .write_data(&vec![value; (SIZE * SIZE * 3) as usize])
            .unwrap();
        out.into_inner()
    }

    #[test]
    fn linear_dng_decodes_without_demosaic() {
        let bytes = linear_dng(32768);

        let frame = decode_raw(Path::new("linear.dng"), &bytes, SourceKind::Dng).unwrap();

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
