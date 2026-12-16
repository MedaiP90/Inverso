//! Export of the final positive image to 16-bit TIFF with an ICC profile.

use std::fs::{self, File, OpenOptions};
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use inverso_core::{CHANNELS, LinearImage, OutputColorSpace};
use tiff::TiffError;
use tiff::encoder::colortype::{ColorType, Gray16, RGB16};
use tiff::encoder::{Compression, DeflateLevel, Predictor, TiffEncoder};
use tiff::tags::Tag;

use crate::icc;

/// Error when an image cannot be exported.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ExportError {
    #[error("cannot write {path}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("cannot write {path}: it is a source file of the export")]
    OverwritesSource { path: PathBuf },

    #[error("cannot encode {path}")]
    Encode {
        path: PathBuf,
        #[source]
        source: TiffError,
    },

    #[error("cannot make the ICC profile for {space:?}")]
    Profile {
        space: OutputColorSpace,
        #[source]
        source: lcms2::Error,
    },
}

impl ExportError {
    fn io(path: &Path, source: std::io::Error) -> Self {
        Self::Io {
            path: path.to_owned(),
            source,
        }
    }
}

/// Compression of an exported TIFF. All methods are lossless.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TiffCompression {
    #[default]
    Deflate,
    Lzw,
    None,
}

/// Settings of a TIFF export.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TiffOptions {
    pub compression: TiffCompression,
    /// Write one gray sample per pixel (the first channel of the image)
    /// with a gray ICC profile, for B&W film. The image must have equal
    /// channels.
    pub gray: bool,
}

/// Writes the final image as a 16-bit RGB TIFF with the ICC profile of
/// `color_space` embedded, or as a 16-bit gray TIFF with a gray profile of
/// the same transfer curve (see [`TiffOptions::gray`]).
///
/// `image` holds encoded output values in 0.0–1.0 (the result of
/// [`OutputTransform::render`](inverso_core::OutputTransform::render)).
/// Values outside that range are clipped.
///
/// `sources` are the input files of the export (the frame, the flat field).
/// This function refuses to replace one of them. The check is here, in the
/// only function that writes the file, so that no caller can skip it.
///
/// The data goes to a temporary file in the same folder first, then the
/// temporary file replaces `path`. Thus an error never leaves a partial file
/// with the final name.
///
/// # Errors
///
/// Returns an error if `path` is one of `sources`, if the profile cannot be
/// made, or if the file cannot be encoded or written.
pub fn export_tiff16(
    image: &LinearImage,
    color_space: OutputColorSpace,
    path: &Path,
    sources: &[&Path],
    options: TiffOptions,
) -> Result<(), ExportError> {
    if is_any_source(path, sources) {
        return Err(ExportError::OverwritesSource {
            path: path.to_owned(),
        });
    }
    let profile =
        icc::output_profile(color_space, options.gray).map_err(|source| ExportError::Profile {
            space: color_space,
            source,
        })?;
    let data = quantize(image, if options.gray { CHANNELS } else { 1 });
    let encode_error = |source| ExportError::Encode {
        path: path.to_owned(),
        source,
    };
    let (width, height) = (
        u32::try_from(image.width()).map_err(|_| encode_error(TiffError::IntSizeError))?,
        u32::try_from(image.height()).map_err(|_| encode_error(TiffError::IntSizeError))?,
    );
    write_atomic(path, |writer| {
        let (compression, predictor) = match options.compression {
            // The horizontal predictor makes smooth image data compress much better.
            TiffCompression::Deflate => (
                Compression::Deflate(DeflateLevel::Balanced),
                Predictor::Horizontal,
            ),
            TiffCompression::Lzw => (Compression::Lzw, Predictor::Horizontal),
            TiffCompression::None => (Compression::Uncompressed, Predictor::None),
        };
        let mut encoder = TiffEncoder::new(writer)
            .map_err(encode_error)?
            .with_compression(compression)
            .with_predictor(predictor);
        if options.gray {
            write_image::<Gray16>(&mut encoder, width, height, profile, &data)
        } else {
            write_image::<RGB16>(&mut encoder, width, height, profile, &data)
        }
        .map_err(encode_error)
    })
}

/// Writes one image of color type `C` with its ICC profile.
fn write_image<C: ColorType<Inner = u16>>(
    encoder: &mut TiffEncoder<&mut BufWriter<File>>,
    width: u32,
    height: u32,
    profile: &[u8],
    data: &[u16],
) -> Result<(), TiffError> {
    let mut tiff = encoder.new_image::<C>(width, height)?;
    tiff.encoder().write_tag(Tag::IccProfile, profile)?;
    tiff.write_data(data)
}

/// Converts 0.0–1.0 values to `u16` with rounding. NaN becomes 0. A `step`
/// of 3 keeps only the first channel of each pixel.
fn quantize(image: &LinearImage, step: usize) -> Vec<u16> {
    image
        .rows()
        .flatten()
        .step_by(step)
        .map(|&value| (value.clamp(0.0, 1.0) * f32::from(u16::MAX)).round() as u16)
        .collect()
}

/// Tells if `path` is the same file as one of `sources`. Paths are compared
/// after symlinks and `..` are resolved. A file that does not exist yet
/// cannot be a source.
fn is_any_source(path: &Path, sources: &[&Path]) -> bool {
    let Ok(target) = fs::canonicalize(path) else {
        return false;
    };
    sources
        .iter()
        .any(|source| fs::canonicalize(source).is_ok_and(|source| source == target))
}

/// Writes a file with `write`, then gives it the name `path` in one rename.
/// If a step fails, the temporary file is removed.
fn write_atomic(
    path: &Path,
    write: impl FnOnce(&mut BufWriter<File>) -> Result<(), ExportError>,
) -> Result<(), ExportError> {
    let io_error = |source| ExportError::io(path, source);
    let temp_path = temp_path_next_to(path)?;
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp_path)
        .map_err(io_error)?;
    // Made only after the open: a name clash must not remove a file of somebody else.
    let mut temp = TempPath {
        path: temp_path,
        renamed: false,
    };
    let mut writer = BufWriter::new(file);
    write(&mut writer)?;
    let file = writer
        .into_inner()
        .map_err(|error| io_error(error.into_error()))?;
    // Sync before the rename, so that a crash cannot leave an empty file with the final name.
    file.sync_all().map_err(io_error)?;
    // Close the file first: Windows can refuse to rename an open file.
    drop(file);
    fs::rename(&temp.path, path).map_err(io_error)?;
    temp.renamed = true;
    Ok(())
}

/// Path of a temporary file, removed on drop unless it was renamed.
struct TempPath {
    path: PathBuf,
    renamed: bool,
}

/// Gives a new hidden file name in the folder of `target`. The rename is
/// atomic only inside one file system, so the folder must be the same.
fn temp_path_next_to(target: &Path) -> Result<PathBuf, ExportError> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let name = target.file_name().ok_or_else(|| {
        ExportError::io(
            target,
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "the path has no file name",
            ),
        )
    })?;
    let path = target.with_file_name(format!(
        ".{}.{}-{}.tmp",
        name.to_string_lossy(),
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    Ok(path)
}

impl Drop for TempPath {
    fn drop(&mut self) {
        if !self.renamed {
            // Ignore the error: the export already failed, and the file may not exist.
            let _ = fs::remove_file(&self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use lcms2::{ColorSpaceSignature, Profile};
    use tiff::decoder::{Decoder, DecodingResult};

    use super::*;

    /// An empty folder of its own for each test, so tests can run in parallel.
    fn test_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("inverso-export-{name}"));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A 3x2 image with the range ends, exact `u16` steps, and values that
    /// must round or clip.
    fn test_image() -> LinearImage {
        let step = 1.0 / 65535.0;
        #[rustfmt::skip]
        let data = vec![
            0.0, 1.0, 0.5,            step, 2.0 * step, 65534.0 * step,
            -0.2, 1.5, f32::NAN,      0.25, 0.75, 0.1,
            0.4 * step, 0.6 * step, 1.0,   0.3, 0.6, 0.9,
        ];
        LinearImage::try_new(3, 2, data).unwrap()
    }

    #[test]
    fn written_file_reads_back_with_the_same_pixels_and_a_profile() {
        let dir = test_dir("round-trip");
        let image = test_image();
        for compression in [
            TiffCompression::Deflate,
            TiffCompression::Lzw,
            TiffCompression::None,
        ] {
            let path = dir.join(format!("{compression:?}.tif"));
            export_tiff16(
                &image,
                OutputColorSpace::Srgb,
                &path,
                &[],
                TiffOptions {
                    compression,
                    gray: false,
                },
            )
            .unwrap();

            let mut decoder = Decoder::new(File::open(&path).unwrap()).unwrap();
            assert_eq!(decoder.dimensions().unwrap(), (3, 2));
            let icc = decoder.get_tag_u8_vec(Tag::IccProfile).unwrap();
            assert_eq!(
                Profile::new_icc(&icc).unwrap().color_space(),
                ColorSpaceSignature::RgbData
            );
            let DecodingResult::U16(pixels) = decoder.read_image().unwrap() else {
                panic!("{compression:?}: the image is not 16-bit");
            };
            #[rustfmt::skip]
            let expected: Vec<u16> = vec![
                0, 65535, 32768,     1, 2, 65534,
                0, 65535, 0,         16384, 49151, 6554,
                0, 1, 65535,         19661, 39321, 58982,
            ];
            assert_eq!(pixels, expected, "{compression:?}");
        }
        assert_eq!(
            fs::read_dir(&dir).unwrap().count(),
            3,
            "no temporary file stays"
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn gray_file_has_one_sample_per_pixel_and_a_gray_profile() {
        let dir = test_dir("gray");
        let path = dir.join("gray.tif");
        let gray = LinearImage::try_new(2, 1, vec![0.25, 0.25, 0.25, 1.0, 1.0, 1.0]).unwrap();
        let options = TiffOptions {
            gray: true,
            ..TiffOptions::default()
        };

        export_tiff16(&gray, OutputColorSpace::Srgb, &path, &[], options).unwrap();

        let mut decoder = Decoder::new(File::open(&path).unwrap()).unwrap();
        assert_eq!(decoder.get_tag_u32(Tag::SamplesPerPixel).unwrap(), 1);
        let icc = decoder.get_tag_u8_vec(Tag::IccProfile).unwrap();
        assert_eq!(
            Profile::new_icc(&icc).unwrap().color_space(),
            ColorSpaceSignature::GrayData
        );
        // The gray curve is the sRGB transfer curve of the RGB export.
        let encoding = icc::ColorEncoding::from_icc(&path, &icc, 1).unwrap();
        for encoded in [0.02, 0.2, 0.5, 0.9] {
            let linear = encoding.curves[0].linearize(encoded);
            let expected = inverso_core::color::srgb_decode(encoded);
            assert!((linear - expected).abs() < 1e-3, "{linear} vs {expected}");
        }
        let DecodingResult::U16(pixels) = decoder.read_image().unwrap() else {
            panic!("the image is not 16-bit");
        };
        assert_eq!(pixels, [16384, 65535]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn failed_write_leaves_no_file() {
        let dir = test_dir("failed-write");
        let path = dir.join("out.tif");
        let result = write_atomic(&path, |writer| {
            std::io::Write::write_all(writer, b"partial data").unwrap();
            Err(ExportError::Encode {
                path: path.clone(),
                source: TiffError::IntSizeError,
            })
        });
        assert!(matches!(result, Err(ExportError::Encode { .. })));
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn failed_write_keeps_the_old_file() {
        let dir = test_dir("failed-overwrite");
        let path = dir.join("out.tif");
        fs::write(&path, b"old").unwrap();
        let result = write_atomic(&path, |_| {
            Err(ExportError::Encode {
                path: path.clone(),
                source: TiffError::IntSizeError,
            })
        });
        assert!(result.is_err());
        assert_eq!(fs::read(&path).unwrap(), b"old");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn source_file_is_not_overwritten() {
        let dir = test_dir("source");
        let source = dir.join("frame.tif");
        fs::write(&source, b"source").unwrap();
        // A different spelling of the same path must also be found.
        let same = dir.join(".").join("frame.tif");
        let result = export_tiff16(
            &test_image(),
            OutputColorSpace::Srgb,
            &same,
            &[&dir.join("flat.tif"), &source],
            TiffOptions::default(),
        );
        assert!(matches!(result, Err(ExportError::OverwritesSource { .. })));
        assert_eq!(fs::read(&source).unwrap(), b"source");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn profile_is_made_once() {
        let first = icc::output_profile(OutputColorSpace::Srgb, false).unwrap();
        let second = icc::output_profile(OutputColorSpace::Srgb, false).unwrap();
        assert!(std::ptr::eq(first, second));
    }
}
