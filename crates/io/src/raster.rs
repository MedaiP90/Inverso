//! TIFF, JPEG, and PNG decoding: pixel values plus ICC profile to linear RGB.

use std::io::Cursor;
use std::path::Path;

use image::codecs::jpeg::JpegDecoder;
use image::{DynamicImage, ImageDecoder};
use inverso_core::{CameraImage, LinearImage};
use tiff::decoder::{Decoder, DecodingResult, Limits};
use tiff::tags::Tag;
use tiff::{ColorType, TiffError};

use crate::decode::{orientation_from_tiff, source_info_from_tiff};
use crate::icc::ColorEncoding;
use crate::{DecodeError, DecodeWarning, DecodedFrame, ExifOrientation, SourceInfo, SourceKind};

/// Encoded sample values of a file, before linearization.
enum Samples {
    U8(Vec<u8>),
    U16(Vec<u16>),
    F32(Vec<f32>),
}

/// Decoded pixels of a gray (1 channel) or RGB (3 channels) file.
struct Raster {
    width: usize,
    height: usize,
    channels: usize,
    samples: Samples,
}

/// Decodes an 8/16-bit integer or 32-bit float TIFF, gray or RGB.
///
/// The embedded ICC profile gives the curves and the matrix. Without a
/// profile, the decoder uses sRGB and adds a warning.
pub(crate) fn decode_tiff(path: &Path, bytes: &[u8]) -> Result<DecodedFrame, DecodeError> {
    let tiff_error = |error| tiff_error(path, error);
    let mut decoder = Decoder::new(Cursor::new(bytes))
        .map_err(tiff_error)?
        .with_limits(Limits::unlimited());
    let (width, height) = decoder.dimensions().map_err(tiff_error)?;
    let channels = match decoder.colortype().map_err(tiff_error)? {
        ColorType::Gray(_) => 1,
        ColorType::RGB(_) => 3,
        other => {
            return Err(DecodeError::unsupported_format(
                path,
                format!("TIFF color type {other:?}, only gray and RGB are supported"),
            ));
        }
    };
    let icc = decoder
        .find_tag(Tag::IccProfile)
        .map_err(tiff_error)?
        .map(|value| value.into_u8_vec())
        .transpose()
        .map_err(tiff_error)?;
    let samples = match decoder.read_image().map_err(tiff_error)? {
        DecodingResult::U8(values) => Samples::U8(values),
        DecodingResult::U16(values) => Samples::U16(values),
        DecodingResult::F32(values) => Samples::F32(values),
        _ => {
            return Err(DecodeError::unsupported_format(
                path,
                "TIFF sample type, only 8/16-bit integer and 32-bit float are supported",
            ));
        }
    };
    let raster = Raster {
        width: width as usize,
        height: height as usize,
        channels,
        samples,
    };

    let (encoding, warnings) = encoding_or_srgb(path, icc.as_deref(), channels)?;
    Ok(DecodedFrame {
        camera_image: linear_image(path, raster, encoding)?,
        kind: SourceKind::Tiff,
        white_balance: [1.0; 3],
        warnings,
        orientation: orientation_from_tiff(bytes),
        source_info: source_info_from_tiff(bytes),
    })
}

/// The color encoding of a file from its ICC profile. Without a profile it
/// is sRGB, with a warning.
fn encoding_or_srgb(
    path: &Path,
    icc: Option<&[u8]>,
    channels: usize,
) -> Result<(ColorEncoding, Vec<DecodeWarning>), DecodeError> {
    Ok(match icc {
        Some(icc) => (ColorEncoding::from_icc(path, icc, channels)?, Vec::new()),
        None => (
            ColorEncoding::srgb(),
            vec![DecodeWarning::MissingIccProfile],
        ),
    })
}

/// Decodes an 8-bit or 16-bit PNG, gray or RGB. A palette becomes RGB, and
/// gray with less than 8 bits becomes 8-bit gray.
///
/// The color rules are the same as for TIFF.
pub(crate) fn decode_png(path: &Path, bytes: &[u8]) -> Result<DecodedFrame, DecodeError> {
    let png_error = |source| DecodeError::corrupt(path, source);
    let mut reader = png_reader(bytes).map_err(png_error)?;
    let (color_type, bit_depth) = reader.output_color_type();
    let channels = match color_type {
        png::ColorType::Grayscale => 1,
        png::ColorType::Rgb => 3,
        // A palette or a gray image with a transparent color also comes here.
        _ => {
            return Err(DecodeError::unsupported_format(
                path,
                "PNG with transparency, only gray and RGB without alpha are supported",
            ));
        }
    };
    let size = reader
        .output_buffer_size()
        .ok_or_else(|| png_error(png::DecodingError::LimitsExceeded))?;
    let mut data = vec![0; size];
    let frame = reader.next_frame(&mut data).map_err(png_error)?;
    data.truncate(frame.buffer_size());
    let samples = if bit_depth == png::BitDepth::Sixteen {
        let (pairs, _) = data.as_chunks::<2>();
        Samples::U16(pairs.iter().map(|pair| u16::from_be_bytes(*pair)).collect())
    } else {
        Samples::U8(data)
    };
    let raster = Raster {
        width: frame.width as usize,
        height: frame.height as usize,
        channels,
        samples,
    };

    let (encoding, warnings) =
        encoding_or_srgb(path, reader.info().icc_profile.as_deref(), channels)?;
    let exif = png_exif(&mut reader);
    Ok(DecodedFrame {
        camera_image: linear_image(path, raster, encoding)?,
        kind: SourceKind::Png,
        white_balance: [1.0; 3],
        warnings,
        orientation: exif_orientation(exif.as_deref()),
        source_info: exif.as_deref().map(exif_source_info).unwrap_or_default(),
    })
}

fn png_reader(bytes: &[u8]) -> Result<png::Reader<Cursor<&[u8]>>, png::DecodingError> {
    // The default limit of 64 MB is too small for large photos.
    let limits = png::Limits { bytes: usize::MAX };
    let mut decoder = png::Decoder::new_with_limits(Cursor::new(bytes), limits);
    decoder.set_transformations(png::Transformations::EXPAND);
    decoder.read_info()
}

/// The EXIF block of a PNG file. It can come after the pixels, so this
/// reads the file to its end. Damage after the pixels is not an error.
fn png_exif(reader: &mut png::Reader<Cursor<&[u8]>>) -> Option<Vec<u8>> {
    if let Err(error) = reader.finish() {
        tracing::debug!(%error, "cannot read the end of the PNG file");
    }
    reader.info().exif_metadata.as_deref().map(<[u8]>::to_vec)
}

/// Reads the metadata of a PNG file without its pixels. Missing or broken
/// metadata gives empty fields.
pub(crate) fn png_source_info(bytes: &[u8]) -> SourceInfo {
    png_exif_block(bytes)
        .map(|exif| exif_source_info(&exif))
        .unwrap_or_default()
}

/// The EXIF block of a PNG file, read without its pixels.
pub(crate) fn png_exif_block(bytes: &[u8]) -> Option<Vec<u8>> {
    png_exif(&mut png_reader(bytes).ok()?)
}

/// Decodes a JPEG file. The ICC profile gives the curves and the matrix;
/// without a profile the file is sRGB, as the JPEG convention says.
pub(crate) fn decode_jpeg(path: &Path, bytes: &[u8]) -> Result<DecodedFrame, DecodeError> {
    let image_error = |source| DecodeError::corrupt(path, source);
    let mut decoder = JpegDecoder::new(Cursor::new(bytes)).map_err(image_error)?;
    let icc = decoder.icc_profile().map_err(image_error)?;
    let exif = decoder.exif_metadata().ok().flatten();
    let decoded = DynamicImage::from_decoder(decoder).map_err(image_error)?;
    let (width, height) = (decoded.width() as usize, decoded.height() as usize);
    let (channels, samples) = match decoded {
        DynamicImage::ImageLuma8(buffer) => (1, buffer.into_raw()),
        other => (3, other.into_rgb8().into_raw()),
    };
    let raster = Raster {
        width,
        height,
        channels,
        samples: Samples::U8(samples),
    };
    let encoding = match icc {
        Some(icc) => ColorEncoding::from_icc(path, &icc, channels)?,
        None => ColorEncoding::srgb(),
    };
    Ok(DecodedFrame {
        camera_image: linear_image(path, raster, encoding)?,
        kind: SourceKind::Jpeg,
        white_balance: [1.0; 3],
        warnings: vec![DecodeWarning::CameraToneCurve],
        orientation: exif_orientation(exif.as_deref()),
        source_info: exif.as_deref().map(exif_source_info).unwrap_or_default(),
    })
}

/// Reads the metadata of a JPEG file without a decode of its pixels.
/// Missing or broken metadata gives empty fields.
pub(crate) fn jpeg_source_info(bytes: &[u8]) -> SourceInfo {
    jpeg_exif_block(bytes)
        .map(|exif| exif_source_info(&exif))
        .unwrap_or_default()
}

/// The EXIF block of a JPEG file, read without its pixels.
pub(crate) fn jpeg_exif_block(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut decoder = JpegDecoder::new(Cursor::new(bytes)).ok()?;
    decoder.exif_metadata().ok().flatten()
}

/// Reads the metadata of the EXIF block of a JPEG or PNG file.
fn exif_source_info(exif: &[u8]) -> SourceInfo {
    source_info_from_tiff(tiff_part(exif))
}

/// Reads the orientation of the EXIF block of a JPEG or PNG file.
fn exif_orientation(exif: Option<&[u8]>) -> ExifOrientation {
    exif.map(|exif| orientation_from_tiff(tiff_part(exif)))
        .unwrap_or_default()
}

/// The TIFF data of an EXIF block, without the JPEG prefix.
pub(crate) fn tiff_part(exif: &[u8]) -> &[u8] {
    exif.strip_prefix(b"Exif\0\0").unwrap_or(exif)
}

/// Linearizes the samples with the curves and attaches the matrix.
fn linear_image(
    path: &Path,
    raster: Raster,
    encoding: ColorEncoding,
) -> Result<CameraImage, DecodeError> {
    let channels = raster.channels;
    let curves = &encoding.curves;
    let data = match &raster.samples {
        Samples::U8(values) => {
            let tables = lookup_tables(&encoding, u8::MAX.into());
            to_rgb(values, channels, |c, v| tables[c][usize::from(v)])
        }
        Samples::U16(values) => {
            let tables = lookup_tables(&encoding, u16::MAX);
            to_rgb(values, channels, |c, v| tables[c][usize::from(v)])
        }
        Samples::F32(values) => to_rgb(values, channels, |c, v| curves[c].linearize(v)),
    };
    let image = LinearImage::try_new(raster.width, raster.height, data)
        .map_err(|source| DecodeError::corrupt(path, source))?;
    Ok(CameraImage {
        image,
        camera_to_xyz: encoding.to_xyz,
    })
}

/// One table per channel for integer samples 0..=`max`: much faster than a
/// curve evaluation for every sample.
fn lookup_tables(encoding: &ColorEncoding, max: u16) -> [Vec<f32>; 3] {
    encoding.curves.each_ref().map(|curve| {
        (0..=max)
            .map(|value| curve.linearize(f32::from(value) / f32::from(max)))
            .collect()
    })
}

/// Makes interleaved RGB. Gray data gets the same value in all channels.
fn to_rgb<T: Copy>(samples: &[T], channels: usize, linear: impl Fn(usize, T) -> f32) -> Vec<f32> {
    let mut rgb = Vec::with_capacity(samples.len() / channels * 3);
    for pixel in samples.chunks_exact(channels) {
        if channels == 1 {
            rgb.extend([linear(0, pixel[0]); 3]);
        } else {
            rgb.extend((0..3).map(|c| linear(c, pixel[c])));
        }
    }
    rgb
}

fn tiff_error(path: &Path, error: TiffError) -> DecodeError {
    match error {
        TiffError::UnsupportedError(_) => DecodeError::unsupported_format(path, error.to_string()),
        _ => DecodeError::corrupt(path, error),
    }
}

#[cfg(test)]
mod tests {
    use image::codecs::jpeg::JpegEncoder;
    use image::{ExtendedColorType, ImageEncoder};
    use inverso_core::Matrix3;
    use inverso_core::color::{SRGB_TO_XYZ, srgb_decode, srgb_encode};
    use lcms2::{CIExyY, CIExyYTRIPLE, Profile, TagSignature, ToneCurve};
    use tiff::encoder::TiffEncoder;
    use tiff::encoder::colortype::{self, ColorType as EncoderColorType};

    use super::*;

    const D65: CIExyY = CIExyY {
        x: 0.3127,
        y: 0.3290,
        Y: 1.0,
    };
    const PATH: &str = "test.tif";

    fn srgb_primaries() -> CIExyYTRIPLE {
        CIExyYTRIPLE {
            Red: CIExyY {
                x: 0.64,
                y: 0.33,
                Y: 1.0,
            },
            Green: CIExyY {
                x: 0.30,
                y: 0.60,
                Y: 1.0,
            },
            Blue: CIExyY {
                x: 0.15,
                y: 0.06,
                Y: 1.0,
            },
        }
    }

    fn linear_rgb_profile() -> Vec<u8> {
        let linear = ToneCurve::new(1.0);
        Profile::new_rgb(&D65, &srgb_primaries(), &[&linear, &linear, &linear])
            .unwrap()
            .icc()
            .unwrap()
    }

    fn gray_profile(gamma: f64) -> Vec<u8> {
        Profile::new_gray(&D65, &ToneCurve::new(gamma))
            .unwrap()
            .icc()
            .unwrap()
    }

    /// An EXIF block that has only the orientation 6 (a quarter turn clockwise).
    fn exif_turned_clockwise() -> Vec<u8> {
        let mut exif = b"II*\0\x08\0\0\0\x01\0".to_vec();
        exif.extend([0x12, 0x01, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0]);
        exif.extend([0; 4]);
        exif
    }

    const TURNED_CLOCKWISE: ExifOrientation = ExifOrientation {
        mirror: false,
        quarter_turns: 1,
    };

    /// A one-row PNG in memory. `data` has 16-bit samples in big-endian order.
    fn png_bytes(info: png::Info<'_>, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut writer = png::Encoder::with_info(&mut out, info)
            .unwrap()
            .write_header()
            .unwrap();
        writer.write_image_data(data).unwrap();
        writer.finish().unwrap();
        out
    }

    fn png_info(
        width: u32,
        color_type: png::ColorType,
        bit_depth: png::BitDepth,
    ) -> png::Info<'static> {
        let mut info = png::Info::with_size(width, 1);
        info.color_type = color_type;
        info.bit_depth = bit_depth;
        info
    }

    fn decode_test_png(bytes: &[u8]) -> Result<DecodedFrame, DecodeError> {
        decode_png(Path::new("test.png"), bytes)
    }

    #[test]
    fn png_8_bit_rgb_without_profile_is_srgb_with_warning() {
        let info = png_info(2, png::ColorType::Rgb, png::BitDepth::Eight);
        let bytes = png_bytes(info, &[0, 128, 255, 255, 64, 0]);

        let frame = decode_test_png(&bytes).unwrap();

        assert_pixel(&frame, 0, [0.0, srgb_decode(128.0 / 255.0), 1.0], 1e-6);
        assert_pixel(&frame, 1, [1.0, srgb_decode(64.0 / 255.0), 0.0], 1e-6);
        assert_eq!(frame.camera_image.camera_to_xyz, SRGB_TO_XYZ);
        assert_eq!(frame.warnings, [DecodeWarning::MissingIccProfile]);
        assert_eq!(frame.kind, SourceKind::Png);
        assert_eq!(frame.orientation, ExifOrientation::default());
    }

    #[test]
    fn png_16_bit_rgb_with_linear_profile_keeps_values() {
        let mut info = png_info(1, png::ColorType::Rgb, png::BitDepth::Sixteen);
        info.icc_profile = Some(linear_rgb_profile().into());
        let bytes = png_bytes(info, &[0, 0, 0x80, 0, 0xff, 0xff]);

        let frame = decode_test_png(&bytes).unwrap();

        assert_pixel(&frame, 0, [0.0, 32768.0 / 65535.0, 1.0], 1e-4);
        assert!(frame.warnings.is_empty());
    }

    #[test]
    fn png_gray_with_gamma_profile_fills_all_channels() {
        for (bit_depth, data) in [
            (png::BitDepth::Eight, &[128][..]),
            (png::BitDepth::Sixteen, &[128, 128][..]),
        ] {
            let mut info = png_info(1, png::ColorType::Grayscale, bit_depth);
            info.icc_profile = Some(gray_profile(2.2).into());

            let frame = decode_test_png(&png_bytes(info, data)).unwrap();

            assert_pixel(&frame, 0, [(128.0_f32 / 255.0).powf(2.2); 3], 1e-3);
        }
    }

    #[test]
    fn png_palette_becomes_rgb() {
        let mut info = png_info(2, png::ColorType::Indexed, png::BitDepth::Eight);
        info.palette = Some(vec![255, 0, 0, 0, 0, 255].into());

        let frame = decode_test_png(&png_bytes(info, &[1, 0])).unwrap();

        assert_pixel(&frame, 0, [0.0, 0.0, 1.0], 1e-6);
        assert_pixel(&frame, 1, [1.0, 0.0, 0.0], 1e-6);
    }

    #[test]
    fn png_with_transparency_is_unsupported() {
        let rgba = png_info(1, png::ColorType::Rgba, png::BitDepth::Eight);
        let mut palette = png_info(1, png::ColorType::Indexed, png::BitDepth::Eight);
        palette.palette = Some(vec![255, 0, 0].into());
        palette.trns = Some(vec![0].into());
        for bytes in [png_bytes(rgba, &[1, 2, 3, 4]), png_bytes(palette, &[0])] {
            let error = decode_test_png(&bytes).unwrap_err();

            assert!(
                matches!(error, DecodeError::UnsupportedFormat { .. }),
                "{error:?}"
            );
            assert!(error.to_string().contains("transparency"), "{error}");
        }
    }

    #[test]
    fn truncated_png_is_corrupt() {
        let info = png_info(1, png::ColorType::Rgb, png::BitDepth::Eight);
        let bytes = png_bytes(info, &[1, 2, 3]);

        let error = decode_test_png(&bytes[..40]).unwrap_err();

        assert!(matches!(error, DecodeError::Corrupt { .. }), "{error:?}");
    }

    #[test]
    fn png_orientation_is_read_before_and_after_the_pixels() {
        let info = || png_info(1, png::ColorType::Rgb, png::BitDepth::Eight);
        let mut early = info();
        early.exif_metadata = Some(exif_turned_clockwise().into());
        let mut late = Vec::new();
        let mut writer = png::Encoder::with_info(&mut late, info())
            .unwrap()
            .write_header()
            .unwrap();
        writer.write_image_data(&[1, 2, 3]).unwrap();
        writer
            .write_chunk(png::chunk::eXIf, &exif_turned_clockwise())
            .unwrap();
        writer.finish().unwrap();

        for bytes in [png_bytes(early, &[1, 2, 3]), late] {
            let frame = decode_test_png(&bytes).unwrap();
            assert_eq!(frame.orientation, TURNED_CLOCKWISE);
        }
    }

    #[test]
    fn jpeg_orientation_is_read() {
        let mut bytes = Vec::new();
        let mut encoder = JpegEncoder::new(&mut bytes);
        encoder.set_exif_metadata(exif_turned_clockwise()).unwrap();
        encoder
            .write_image(&[128; 3 * 8 * 4], 8, 4, ExtendedColorType::Rgb8)
            .unwrap();

        let frame = decode_jpeg(Path::new("test.jpg"), &bytes).unwrap();

        assert_eq!(frame.orientation, TURNED_CLOCKWISE);
        // The decoder must not turn the pixels itself.
        assert_eq!(frame.camera_image.image.width(), 8);
    }

    #[test]
    fn tiff_orientation_is_read() {
        let mut out = Cursor::new(Vec::new());
        let mut encoder = TiffEncoder::new(&mut out).unwrap();
        let mut image = encoder.new_image::<colortype::RGB8>(2, 1).unwrap();
        image.encoder().write_tag(Tag::Orientation, 6_u16).unwrap();
        image.write_data(&[1, 2, 3, 4, 5, 6]).unwrap();

        let frame = decode_tiff(Path::new(PATH), &out.into_inner()).unwrap();

        assert_eq!(frame.orientation, TURNED_CLOCKWISE);
        assert_eq!(frame.camera_image.image.width(), 2);
    }

    /// Writes a TIFF in memory, with an optional ICC profile and camera make.
    fn tiff_bytes<C: EncoderColorType>(width: u32, data: &[C::Inner], icc: Option<&[u8]>) -> Vec<u8>
    where
        [C::Inner]: tiff::encoder::TiffValue,
    {
        let height = (data.len() / C::BITS_PER_SAMPLE.len()) as u32 / width;
        let mut out = Cursor::new(Vec::new());
        let mut encoder = TiffEncoder::new(&mut out).unwrap();
        let mut image = encoder.new_image::<C>(width, height).unwrap();
        image.encoder().write_tag(Tag::Make, "Fujifilm").unwrap();
        if let Some(icc) = icc {
            image.encoder().write_tag(Tag::IccProfile, icc).unwrap();
        }
        image.write_data(data).unwrap();
        out.into_inner()
    }

    fn jpeg_bytes(pixel: &[u8], color: ExtendedColorType, icc: Option<Vec<u8>>) -> Vec<u8> {
        let data: Vec<u8> = pixel
            .iter()
            .copied()
            .cycle()
            .take(pixel.len() * 64)
            .collect();
        let mut out = Vec::new();
        let mut encoder = JpegEncoder::new_with_quality(&mut out, 100);
        if let Some(icc) = icc {
            encoder.set_icc_profile(icc).unwrap();
        }
        encoder.write_image(&data, 8, 8, color).unwrap();
        out
    }

    fn assert_pixel(frame: &DecodedFrame, x: usize, want: [f32; 3], tolerance: f32) {
        let got = frame.camera_image.image.pixel(x, 0).unwrap();
        for (g, w) in got.iter().zip(want) {
            assert!(
                (g - w).abs() < tolerance,
                "pixel {x} is {got:?}, expected {want:?}"
            );
        }
    }

    fn assert_matrix_close(got: Matrix3, want: Matrix3) {
        for (g, w) in got.0.iter().flatten().zip(want.0.iter().flatten()) {
            assert!((g - w).abs() < 2e-3, "matrix {got:?} is not {want:?}");
        }
    }

    #[test]
    fn tiff_8_bit_rgb_with_srgb_profile_is_linearized() {
        let icc = Profile::new_srgb().icc().unwrap();
        let bytes = tiff_bytes::<colortype::RGB8>(2, &[0, 128, 255, 255, 64, 0], Some(&icc));

        let frame = decode_tiff(Path::new(PATH), &bytes).unwrap();

        let mid = srgb_decode(128.0 / 255.0);
        assert_pixel(&frame, 0, [0.0, mid, 1.0], 1e-3);
        assert_pixel(&frame, 1, [1.0, srgb_decode(64.0 / 255.0), 0.0], 1e-3);
        assert_matrix_close(frame.camera_image.camera_to_xyz, SRGB_TO_XYZ);
        assert!(frame.warnings.is_empty());
        assert_eq!(frame.kind, SourceKind::Tiff);
        assert_eq!(frame.source_info.make.as_deref(), Some("Fujifilm"));
    }

    #[test]
    fn tiff_8_bit_rgb_without_profile_is_srgb_with_warning() {
        let bytes = tiff_bytes::<colortype::RGB8>(1, &[128, 128, 128], None);

        let frame = decode_tiff(Path::new(PATH), &bytes).unwrap();

        assert_pixel(&frame, 0, [srgb_decode(128.0 / 255.0); 3], 1e-6);
        assert_eq!(frame.camera_image.camera_to_xyz, SRGB_TO_XYZ);
        assert_eq!(frame.warnings, [DecodeWarning::MissingIccProfile]);
    }

    #[test]
    fn tiff_16_bit_rgb_with_linear_profile_keeps_values() {
        let icc = linear_rgb_profile();
        let bytes = tiff_bytes::<colortype::RGB16>(1, &[0, 32768, 65535], Some(&icc));

        let frame = decode_tiff(Path::new(PATH), &bytes).unwrap();

        assert_pixel(&frame, 0, [0.0, 0.5, 1.0], 1e-4);
        assert_matrix_close(frame.camera_image.camera_to_xyz, SRGB_TO_XYZ);
    }

    #[test]
    fn tiff_16_bit_gray_with_gamma_profile_fills_all_channels() {
        let icc = gray_profile(2.2);
        let bytes = tiff_bytes::<colortype::Gray16>(1, &[32768], Some(&icc));

        let frame = decode_tiff(Path::new(PATH), &bytes).unwrap();

        assert_pixel(&frame, 0, [0.5_f32.powf(2.2); 3], 1e-3);
        assert!(frame.warnings.is_empty());
    }

    #[test]
    fn tiff_32_bit_float_rgb_with_linear_profile_keeps_values() {
        let icc = linear_rgb_profile();
        let bytes = tiff_bytes::<colortype::RGB32Float>(1, &[0.1, 0.5, 0.9], Some(&icc));

        let frame = decode_tiff(Path::new(PATH), &bytes).unwrap();

        assert_pixel(&frame, 0, [0.1, 0.5, 0.9], 1e-4);
    }

    #[test]
    fn tiff_32_bit_float_gray_without_profile_is_srgb() {
        let bytes = tiff_bytes::<colortype::Gray32Float>(2, &[0.25, 0.75], None);

        let frame = decode_tiff(Path::new(PATH), &bytes).unwrap();

        assert_pixel(&frame, 0, [srgb_decode(0.25); 3], 1e-6);
        assert_pixel(&frame, 1, [srgb_decode(0.75); 3], 1e-6);
        assert_eq!(frame.warnings, [DecodeWarning::MissingIccProfile]);
    }

    #[test]
    fn tiff_with_lut_profile_is_unsupported() {
        let mut profile = Profile::new_srgb();
        profile.remove_tag(TagSignature::RedColorantTag);
        let icc = profile.icc().unwrap();
        let bytes = tiff_bytes::<colortype::RGB8>(1, &[1, 2, 3], Some(&icc));

        let error = decode_tiff(Path::new(PATH), &bytes).unwrap_err();

        assert!(
            matches!(error, DecodeError::UnsupportedFormat { .. }),
            "{error:?}"
        );
        assert!(error.to_string().contains("LUT-based"), "{error}");
    }

    #[test]
    fn tiff_with_gray_profile_on_rgb_data_is_unsupported() {
        let icc = gray_profile(1.0);
        let bytes = tiff_bytes::<colortype::RGB8>(1, &[1, 2, 3], Some(&icc));

        let error = decode_tiff(Path::new(PATH), &bytes).unwrap_err();

        assert!(
            matches!(error, DecodeError::UnsupportedFormat { .. }),
            "{error:?}"
        );
    }

    #[test]
    fn truncated_tiff_is_corrupt() {
        let bytes = tiff_bytes::<colortype::RGB8>(1, &[1, 2, 3], None);

        let error = decode_tiff(Path::new(PATH), &bytes[..12]).unwrap_err();

        assert!(matches!(error, DecodeError::Corrupt { .. }), "{error:?}");
    }

    #[test]
    fn jpeg_without_profile_uses_inverse_srgb_curve_and_warns() {
        let bytes = jpeg_bytes(&[200, 100, 50], ExtendedColorType::Rgb8, None);

        let frame = decode_jpeg(Path::new("test.jpg"), &bytes).unwrap();

        let got = frame
            .camera_image
            .image
            .pixel(3, 3)
            .unwrap()
            .map(|v| srgb_encode(v) * 255.0);
        for (g, w) in got.iter().zip([200.0, 100.0, 50.0]) {
            assert!((g - w).abs() < 3.0, "pixel is {got:?} in sRGB 0..255");
        }
        assert_eq!(frame.camera_image.camera_to_xyz, SRGB_TO_XYZ);
        assert_eq!(frame.warnings, [DecodeWarning::CameraToneCurve]);
        assert_eq!(frame.kind, SourceKind::Jpeg);
    }

    #[test]
    fn jpeg_gray_with_linear_profile_keeps_values() {
        let bytes = jpeg_bytes(&[128], ExtendedColorType::L8, Some(gray_profile(1.0)));

        let frame = decode_jpeg(Path::new("test.jpg"), &bytes).unwrap();

        assert_pixel(&frame, 0, [128.0 / 255.0; 3], 2.0 / 255.0);
    }
}
