//! Decoders that turn input files into a linear [`CameraImage`].

use std::path::Path;

use image::DynamicImage;
use inverso_core::{CameraImage, LinearImage, Matrix3};
use rawler::RawImage;
use rawler::imgop::develop::{Intermediate, ProcessingStep, RawDevelop};
use rawler::imgop::matrix::pseudo_inverse;
use rawler::imgop::xyz::Illuminant;

use crate::DecodeError;

/// Decodes a camera RAW file into linear camera RGB in the range 0.0–1.0.
///
/// The decoder subtracts the black level, scales by the white level, and
/// demosaics (Bayer and X-Trans). It applies no tone curve and no white
/// balance (all multipliers are 1.0).
///
/// # Errors
///
/// Returns an error if `rawler` cannot read the file or the camera, or if
/// the file has no 3-color data or no D65 color matrix.
pub fn decode_raw(path: &Path) -> Result<CameraImage, DecodeError> {
    let raw_error = |source: rawler::RawlerError| DecodeError::Raw {
        path: path.to_owned(),
        source: source.into(),
    };
    let raw = rawler::decode_file(path).map_err(raw_error)?;
    tracing::debug!(make = %raw.make, model = %raw.model, width = raw.width, height = raw.height, "decoded RAW");

    if raw.is_monochrome() {
        // rawler panics on monochrome data in this pipeline, so stop here.
        return Err(unsupported(path, "monochrome sensor"));
    }
    let camera_to_xyz =
        camera_to_xyz(&raw).ok_or_else(|| unsupported(path, "no 3x3 D65 color matrix"))?;

    // No active-area crop during demosaic: rawler panics on that step for rotated Fujifilm SuperCCD files.
    // The default crop below gives the same visible area.
    let develop = RawDevelop::new_with(&[
        ProcessingStep::Rescale,
        ProcessingStep::Demosaic,
        ProcessingStep::CropDefault,
    ]);
    let Intermediate::ThreeColor(pixels) = develop.develop_intermediate(&raw).map_err(raw_error)?
    else {
        return Err(unsupported(path, "sensor without 3-color demosaic"));
    };
    let size = pixels.dim();
    let image = LinearImage::try_new(size.w, size.h, pixels.flatten()).map_err(|source| {
        DecodeError::InvalidImage {
            path: path.to_owned(),
            source,
        }
    })?;
    Ok(CameraImage {
        image,
        camera_to_xyz,
    })
}

/// Decodes a 16-bit RGB TIFF file into linear RGB in the range 0.0–1.0.
///
/// # Errors
///
/// Returns an error if the file cannot be read or is not 16-bit RGB.
pub fn decode_tiff(path: &Path) -> Result<CameraImage, DecodeError> {
    let decoded = image::open(path).map_err(|source| DecodeError::Image {
        path: path.to_owned(),
        source: source.into(),
    })?;
    let DynamicImage::ImageRgb16(buffer) = decoded else {
        return Err(unsupported(path, "TIFF is not 16-bit RGB"));
    };
    let (width, height) = (buffer.width() as usize, buffer.height() as usize);
    let data = buffer
        .into_raw()
        .into_iter()
        .map(|value| f32::from(value) / f32::from(u16::MAX))
        .collect();
    let image =
        LinearImage::try_new(width, height, data).map_err(|source| DecodeError::InvalidImage {
            path: path.to_owned(),
            source,
        })?;
    // shortcut: assumes linear data in camera space and ignores any ICC profile; add ICC support with full input decoding.
    Ok(CameraImage {
        image,
        camera_to_xyz: Matrix3::IDENTITY,
    })
}

/// Inverts the XYZ-to-camera color matrix of the file.
fn camera_to_xyz(raw: &RawImage) -> Option<Matrix3> {
    // shortcut: uses only the D65 matrix, without adaptation from other illuminants; add that if a camera has no D65 matrix.
    let (_, flat) = raw.color_matrix_find_first([Illuminant::D65])?;
    let [r0, r1, r2, g0, g1, g2, b0, b1, b2] = flat[..] else {
        return None;
    };
    let xyz_to_camera = [[r0, r1, r2], [g0, g1, g2], [b0, b1, b2]];
    Some(Matrix3(pseudo_inverse(xyz_to_camera)))
}

fn unsupported(path: &Path, reason: &str) -> DecodeError {
    DecodeError::Unsupported {
        path: path.to_owned(),
        reason: reason.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use image::{ImageBuffer, Rgb};

    use super::*;

    #[test]
    fn decode_tiff_reads_16_bit_rgb_as_linear_unit_range() {
        let path = std::env::temp_dir().join("inverso-decode-tiff-test.tif");
        let buffer: ImageBuffer<Rgb<u16>, Vec<u16>> =
            ImageBuffer::from_raw(2, 1, vec![0, 32768, 65535, 65535, 0, 0]).unwrap();
        buffer.save(&path).unwrap();

        let decoded = decode_tiff(&path).unwrap();
        std::fs::remove_file(&path).unwrap();

        assert_eq!(decoded.image.width(), 2);
        assert_eq!(decoded.image.pixel(1, 0), Some([1.0, 0.0, 0.0]));
        let mid = decoded.image.pixel(0, 0).unwrap()[1];
        assert!((mid - 0.5).abs() < 1e-4, "mid gray is {mid}");
        assert_eq!(decoded.camera_to_xyz, Matrix3::IDENTITY);
    }

    #[test]
    fn decode_raw_returns_error_for_missing_file() {
        let result = decode_raw(Path::new("does-not-exist.raf"));
        assert!(matches!(result, Err(DecodeError::Raw { .. })));
    }
}
