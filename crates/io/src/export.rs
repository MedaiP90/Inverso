//! Export of the final positive image to TIFF, PNG, or JPEG, with the ICC
//! profile of its color space and the EXIF and XMP metadata embedded.

use std::borrow::Cow;
use std::error::Error as StdError;
use std::fs::{self, File, OpenOptions};
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use inverso_core::{CHANNELS, LinearImage, OutputColorSpace};
use serde::{Deserialize, Serialize};
use tiff::encoder::colortype::{ColorType, Gray8, Gray16, RGB8, RGB16};
use tiff::encoder::{
    Compression, DeflateLevel, DirectoryEncoder, Predictor, TiffEncoder, TiffKindStandard,
    TiffValue,
};
use tiff::tags::Tag;
use tiff::{Directory, TiffError};

use crate::exif_ifd::{self, RawEntry};
use crate::{MetadataBlock, icc};

/// Default quality of a JPEG export.
pub const DEFAULT_JPEG_QUALITY: u8 = 92;

/// JPEG quality from which the color keeps full resolution (4:4:4). Below
/// it, color has half the width and height (4:2:0) for smaller files.
const FULL_COLOR_JPEG_QUALITY: u8 = 90;

/// Keyword of the PNG `iTXt` chunk that holds the XMP packet.
const PNG_XMP_KEYWORD: &str = "XML:com.adobe.xmp";
/// Start of the JPEG APP1 segment that holds the XMP packet.
const JPEG_XMP_HEADER: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
/// TIFF tag of the XMP packet.
const TIFF_XMP_TAG: u16 = 700;
/// TIFF tags that the encoder writes itself. An EXIF block can hold some of
/// them too, but there they do not describe the exported image.
const TIFF_OWN_TAGS: [u16; 17] = [
    256, 257, 258, 259, 262, 273, 277, 278, 279, 282, 283, 284, 296, 317, 339, 700, 34675,
];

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
        source: Box<dyn StdError + Send + Sync>,
    },

    #[error("cannot make the ICC profile for {space:?}")]
    Profile {
        space: OutputColorSpace,
        #[source]
        source: lcms2::Error,
    },

    #[error("{format:?} cannot hold the {space:?} color space: it needs 16 bits per channel")]
    Unsupported {
        format: ExportFormat,
        space: OutputColorSpace,
    },

    #[error("the JPEG quality must be 1 to 100, not {0}")]
    InvalidQuality(u8),
}

impl ExportError {
    fn io(path: &Path, source: std::io::Error) -> Self {
        Self::Io {
            path: path.to_owned(),
            source,
        }
    }

    fn encode(path: &Path, source: impl Into<Box<dyn StdError + Send + Sync>>) -> Self {
        Self::Encode {
            path: path.to_owned(),
            source: source.into(),
        }
    }
}

/// Compression of an exported TIFF. All methods are lossless.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TiffCompression {
    #[default]
    Deflate,
    Lzw,
    None,
}

/// Bits per channel of an exported file. Files store it as the number 8
/// or 16.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "u8", into = "u8")]
pub enum BitDepth {
    Eight,
    #[default]
    Sixteen,
}

/// Error of a bit depth that is not 8 or 16.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[error("invalid bit depth {0}: use 8 or 16")]
pub struct InvalidBitDepth(pub u8);

impl TryFrom<u8> for BitDepth {
    type Error = InvalidBitDepth;

    fn try_from(bits: u8) -> Result<Self, Self::Error> {
        match bits {
            8 => Ok(Self::Eight),
            16 => Ok(Self::Sixteen),
            other => Err(InvalidBitDepth(other)),
        }
    }
}

impl From<BitDepth> for u8 {
    fn from(depth: BitDepth) -> Self {
        match depth {
            BitDepth::Eight => 8,
            BitDepth::Sixteen => 16,
        }
    }
}

/// File format of an export, with its own settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportFormat {
    Tiff {
        depth: BitDepth,
        compression: TiffCompression,
    },
    Png {
        depth: BitDepth,
    },
    /// Always 8 bits. `quality` is 1 to 100.
    Jpeg {
        quality: u8,
    },
}

impl Default for ExportFormat {
    fn default() -> Self {
        Self::Tiff {
            depth: BitDepth::Sixteen,
            compression: TiffCompression::Deflate,
        }
    }
}

impl ExportFormat {
    /// Bits per channel of the file.
    pub fn depth(self) -> BitDepth {
        match self {
            Self::Tiff { depth, .. } | Self::Png { depth } => depth,
            Self::Jpeg { .. } => BitDepth::Eight,
        }
    }

    /// Tells if this format can hold `space`. ProPhoto needs 16 bits: its
    /// wide gamut gives visible banding in 8 bits.
    pub fn supports(self, space: OutputColorSpace) -> bool {
        space != OutputColorSpace::ProPhoto || self.depth() == BitDepth::Sixteen
    }

    /// File name extension of the format, without the dot.
    pub fn extension(self) -> &'static str {
        match self {
            Self::Tiff { .. } => "tif",
            Self::Png { .. } => "png",
            Self::Jpeg { .. } => "jpg",
        }
    }
}

/// Settings of an export.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ExportOptions {
    pub format: ExportFormat,
    /// The color space that `image` is encoded in. The export does not
    /// convert: it embeds the ICC profile of this space.
    pub color_space: OutputColorSpace,
    /// Write one gray sample per pixel (the first channel of the image)
    /// with a gray ICC profile, for B&W film. The image must have equal
    /// channels.
    pub gray: bool,
}

impl ExportOptions {
    /// Checks that the settings can make a file.
    ///
    /// # Errors
    ///
    /// Returns an error if the format cannot hold the color space or if the
    /// JPEG quality is not 1 to 100.
    pub fn validate(&self) -> Result<(), ExportError> {
        if !self.format.supports(self.color_space) {
            return Err(ExportError::Unsupported {
                format: self.format,
                space: self.color_space,
            });
        }
        if let ExportFormat::Jpeg { quality } = self.format
            && !(1..=100).contains(&quality)
        {
            return Err(ExportError::InvalidQuality(quality));
        }
        Ok(())
    }
}

/// Samples of the image, quantized to the bit depth of the file.
enum Samples {
    U8(Vec<u8>),
    U16(Vec<u16>),
}

/// Writes the final image in the format of `options`, with the ICC profile
/// of its color space and, if given, the EXIF and XMP of `metadata`.
///
/// `image` holds encoded output values in 0.0–1.0 (the result of
/// [`OutputTransform::render`](inverso_core::OutputTransform::render)).
/// Values outside that range are clipped. 8-bit files get a dither before
/// the quantization, so smooth gradients show no banding.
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
/// Returns an error if the format cannot hold the color space, if the JPEG
/// quality is not 1 to 100, if `path` is one of `sources`, if the profile
/// cannot be made, or if the file cannot be encoded or written.
pub fn export(
    image: &LinearImage,
    options: &ExportOptions,
    metadata: Option<&MetadataBlock>,
    path: &Path,
    sources: &[&Path],
) -> Result<(), ExportError> {
    options.validate()?;
    let ExportOptions {
        format,
        color_space,
        gray,
    } = *options;
    if is_any_source(path, sources) {
        return Err(ExportError::OverwritesSource {
            path: path.to_owned(),
        });
    }
    let profile =
        icc::output_profile(color_space, gray).map_err(|source| ExportError::Profile {
            space: color_space,
            source,
        })?;
    let step = if gray { CHANNELS } else { 1 };
    let samples = match format.depth() {
        BitDepth::Eight => Samples::U8(dither_u8(image, step)),
        BitDepth::Sixteen => Samples::U16(quantize_u16(image, step)),
    };
    let size = (image.width(), image.height());
    let file = EncodedFile {
        size,
        gray,
        profile,
        metadata,
    };
    write_atomic(path, |writer| {
        match format {
            ExportFormat::Tiff { compression, .. } => {
                file.write_tiff(writer, compression, &samples)
            }
            ExportFormat::Png { .. } => file.write_png(writer, &samples),
            ExportFormat::Jpeg { quality } => match &samples {
                Samples::U8(data) => file.write_jpeg(writer, quality, data),
                Samples::U16(_) => unreachable!("a JPEG export is always 8 bits"),
            },
        }
        .map_err(|source| ExportError::encode(path, source))
    })
}

/// What every file of an export holds besides its samples.
struct EncodedFile<'a> {
    size: (usize, usize),
    gray: bool,
    profile: &'a [u8],
    metadata: Option<&'a MetadataBlock>,
}

type EncodeResult = Result<(), Box<dyn StdError + Send + Sync>>;

impl EncodedFile<'_> {
    fn write_tiff(
        &self,
        writer: &mut BufWriter<File>,
        compression: TiffCompression,
        samples: &Samples,
    ) -> EncodeResult {
        let (compression, predictor) = match compression {
            // The horizontal predictor makes smooth image data compress much better.
            TiffCompression::Deflate => (
                Compression::Deflate(DeflateLevel::Balanced),
                Predictor::Horizontal,
            ),
            TiffCompression::Lzw => (Compression::Lzw, Predictor::Horizontal),
            TiffCompression::None => (Compression::Uncompressed, Predictor::None),
        };
        let mut encoder = TiffEncoder::new(writer)?
            .with_compression(compression)
            .with_predictor(predictor);
        match (samples, self.gray) {
            (Samples::U8(data), true) => self.write_tiff_image::<Gray8>(&mut encoder, data),
            (Samples::U8(data), false) => self.write_tiff_image::<RGB8>(&mut encoder, data),
            (Samples::U16(data), true) => self.write_tiff_image::<Gray16>(&mut encoder, data),
            (Samples::U16(data), false) => self.write_tiff_image::<RGB16>(&mut encoder, data),
        }
    }

    /// Writes one image of color type `C`: first the Exif sub-IFD, then the
    /// image IFD with the profile, the IFD0 tags of the EXIF block, a
    /// pointer to the Exif sub-IFD, and the XMP packet.
    fn write_tiff_image<C: ColorType>(
        &self,
        encoder: &mut TiffEncoder<&mut BufWriter<File>>,
        data: &[C::Inner],
    ) -> EncodeResult
    where
        [C::Inner]: TiffValue,
    {
        let (width, height) = (u32::try_from(self.size.0)?, u32::try_from(self.size.1)?);
        let entries = self
            .metadata
            .map(|metadata| exif_ifd::read(&metadata.exif))
            .transpose()?
            .unwrap_or_default();
        let exif_offset = if entries.exif.is_empty() {
            None
        } else {
            let mut directory = encoder.extra_directory()?;
            add_entries(&mut directory, &entries.exif)?;
            Some(directory.finish_with_offsets()?.offset)
        };
        let mut tiff = encoder.new_image::<C>(width, height)?;
        let directory = tiff.encoder();
        directory.write_tag(Tag::IccProfile, self.profile)?;
        add_entries(directory, &entries.main)?;
        if let Some(offset) = exif_offset {
            directory.write_tag(Tag::ExifDirectory, offset)?;
        }
        if let Some(metadata) = self.metadata {
            directory.write_tag(
                Tag::from_u16_exhaustive(TIFF_XMP_TAG),
                metadata.xmp.as_bytes(),
            )?;
        }
        tiff.write_data(data)?;
        Ok(())
    }

    fn write_png(&self, writer: &mut BufWriter<File>, samples: &Samples) -> EncodeResult {
        let mut info =
            png::Info::with_size(u32::try_from(self.size.0)?, u32::try_from(self.size.1)?);
        info.color_type = if self.gray {
            png::ColorType::Grayscale
        } else {
            png::ColorType::Rgb
        };
        info.icc_profile = Some(Cow::Borrowed(self.profile));
        info.exif_metadata = self
            .metadata
            .map(|metadata| Cow::Borrowed(&metadata.exif[..]));
        let bytes: Cow<'_, [u8]> = match samples {
            Samples::U8(data) => {
                info.bit_depth = png::BitDepth::Eight;
                Cow::Borrowed(data)
            }
            Samples::U16(data) => {
                info.bit_depth = png::BitDepth::Sixteen;
                // PNG stores 16-bit samples in big-endian order.
                Cow::Owned(data.iter().flat_map(|value| value.to_be_bytes()).collect())
            }
        };
        let mut encoder = png::Encoder::with_info(writer, info)?;
        encoder.set_compression(png::Compression::Balanced);
        if let Some(metadata) = self.metadata {
            encoder.add_itxt_chunk(PNG_XMP_KEYWORD.to_owned(), metadata.xmp.clone())?;
        }
        let mut png = encoder.write_header()?;
        png.write_image_data(&bytes)?;
        png.finish()?;
        Ok(())
    }

    fn write_jpeg(&self, writer: &mut BufWriter<File>, quality: u8, data: &[u8]) -> EncodeResult {
        let (width, height) = (u16::try_from(self.size.0)?, u16::try_from(self.size.1)?);
        let mut encoder = jpeg_encoder::Encoder::new(writer, quality);
        if quality >= FULL_COLOR_JPEG_QUALITY {
            // Full color resolution keeps saturated edges and color grain sharp.
            encoder.set_sampling_factor(jpeg_encoder::SamplingFactor::R_4_4_4);
        }
        // Split in APP2 segments by the encoder if the profile is large.
        encoder.add_icc_profile(self.profile)?;
        if let Some(metadata) = self.metadata {
            encoder.add_exif_metadata(&metadata.exif)?;
            encoder.add_app_segment(1, [JPEG_XMP_HEADER, metadata.xmp.as_bytes()].concat())?;
        }
        let color = if self.gray {
            jpeg_encoder::ColorType::Luma
        } else {
            jpeg_encoder::ColorType::Rgb
        };
        encoder.encode(data, width, height, color)?;
        Ok(())
    }
}

/// Adds the EXIF entries to a TIFF directory, except the tags that the
/// encoder writes itself.
///
/// shortcut: the values are copied as little-endian bytes and the encoder
/// writes in the byte order of the host, so this is right only on
/// little-endian hosts (all release targets); swap the bytes per field type
/// to support a big-endian host.
fn add_entries(
    directory: &mut DirectoryEncoder<'_, &mut BufWriter<File>, TiffKindStandard>,
    entries: &[RawEntry],
) -> Result<(), TiffError> {
    let mut written = Vec::with_capacity(entries.len());
    for entry in entries
        .iter()
        .filter(|entry| !TIFF_OWN_TAGS.contains(&entry.tag))
    {
        let value = directory.write_entry_bytes(entry.field_type, &entry.data)?;
        written.push((Tag::from_u16_exhaustive(entry.tag), value));
    }
    directory.extend_from(&Directory::from_iter(written));
    Ok(())
}

/// Converts 0.0–1.0 values to `u16` with rounding. NaN becomes 0. A `step`
/// of 3 keeps only the first channel of each pixel.
fn quantize_u16(image: &LinearImage, step: usize) -> Vec<u16> {
    image
        .rows()
        .flatten()
        .step_by(step)
        .map(|&value| (value.clamp(0.0, 1.0) * f32::from(u16::MAX)).round() as u16)
        .collect()
}

/// Converts 0.0–1.0 values to `u8` with a triangular (TPDF) dither of up to
/// one step: plain rounding gives bands in smooth gradients like skies. The
/// noise has a fixed seed, so the same image always gives the same file.
/// NaN becomes 0. A `step` of 3 keeps only the first channel of each pixel.
fn dither_u8(image: &LinearImage, step: usize) -> Vec<u8> {
    let mut noise = Noise(0x9E37_79B9);
    image
        .rows()
        .flatten()
        .step_by(step)
        .map(|&value| {
            let scaled = value.clamp(0.0, 1.0) * f32::from(u8::MAX);
            (scaled + noise.triangular()).round().clamp(0.0, 255.0) as u8
        })
        .collect()
}

/// Small xorshift noise generator for the dither.
struct Noise(u32);

impl Noise {
    /// A uniform value in 0.0..1.0.
    fn uniform(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (self.0 >> 8) as f32 / (1 << 24) as f32
    }

    /// A value in -1.0..1.0 with a triangular distribution: the sum of two
    /// uniform values. Its error does not depend on the image signal.
    fn triangular(&mut self) -> f32 {
        self.uniform() - self.uniform()
    }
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
            let options = ExportOptions {
                format: ExportFormat::Tiff {
                    depth: BitDepth::Sixteen,
                    compression,
                },
                ..ExportOptions::default()
            };
            export(&image, &options, None, &path, &[]).unwrap();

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
        let options = ExportOptions {
            gray: true,
            ..ExportOptions::default()
        };

        export(&gray, &options, None, &path, &[]).unwrap();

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

    /// The metadata block of frame 7 of a roll with a camera (an IFD0 tag)
    /// and an ISO (an Exif sub-IFD tag).
    fn metadata_block() -> MetadataBlock {
        let roll = inverso_project::RollMetadata {
            camera_make: "Nikon".into(),
            iso: std::num::NonZeroU32::new(400),
            film_stock: "Kodak Portra 400".into(),
            ..Default::default()
        };
        crate::MetadataTemplate::new(
            &roll,
            inverso_core::FilmType::C41,
            inverso_project::FilmFormat::Mm35,
        )
        .frame(7, Some("2026:12:09 10:30:00"))
        .unwrap()
    }

    /// A 16x8 gray ramp, the same in all channels.
    fn ramp() -> LinearImage {
        let data = (0..16 * 8)
            .flat_map(|index| [(index % 16) as f32 / 15.0; CHANNELS])
            .collect();
        LinearImage::try_new(16, 8, data).unwrap()
    }

    /// What a written file holds, as a decoder reads it back.
    struct ReadBack {
        size: (u32, u32),
        /// Samples per pixel and bits per sample.
        samples: (u8, u8),
        icc: Option<Vec<u8>>,
        xmp: Option<Vec<u8>>,
    }

    /// Reads a TIFF with the `tiff` crate (the TIFF decoder of `image`
    /// fails on its tag reads), a PNG or JPEG with `image`.
    fn read_back(path: &Path) -> ReadBack {
        use image::{ImageDecoder, ImageReader};
        use tiff::ColorType as Tiff;

        if path.extension().is_some_and(|extension| extension == "tif") {
            let mut decoder = Decoder::new(File::open(path).unwrap()).unwrap();
            let samples = match decoder.colortype().unwrap() {
                Tiff::Gray(bits) => (1, bits),
                Tiff::RGB(bits) => (3, bits),
                other => panic!("unexpected color type {other:?}"),
            };
            return ReadBack {
                size: decoder.dimensions().unwrap(),
                samples,
                icc: decoder.get_tag_u8_vec(Tag::IccProfile).ok(),
                xmp: decoder
                    .get_tag_u8_vec(Tag::from_u16_exhaustive(TIFF_XMP_TAG))
                    .ok(),
            };
        }
        let mut decoder = ImageReader::open(path)
            .unwrap()
            .with_guessed_format()
            .unwrap()
            .into_decoder()
            .unwrap();
        let color = decoder.color_type();
        let channels = color.channel_count();
        ReadBack {
            size: decoder.dimensions(),
            samples: (channels, color.bytes_per_pixel() / channels * 8),
            icc: decoder.icc_profile().unwrap(),
            xmp: decoder.xmp_metadata().unwrap(),
        }
    }

    /// Every format, bit depth, and supported color space, in color and in
    /// gray, reads back with its size, depth, profile, EXIF, and XMP.
    #[test]
    fn every_format_holds_its_profile_and_metadata() {
        let dir = test_dir("formats");
        let metadata = metadata_block();
        let formats = [
            ("tif", ExportFormat::default()),
            (
                "tif",
                ExportFormat::Tiff {
                    depth: BitDepth::Eight,
                    compression: TiffCompression::Lzw,
                },
            ),
            (
                "png",
                ExportFormat::Png {
                    depth: BitDepth::Sixteen,
                },
            ),
            (
                "png",
                ExportFormat::Png {
                    depth: BitDepth::Eight,
                },
            ),
            (
                "jpg",
                ExportFormat::Jpeg {
                    quality: DEFAULT_JPEG_QUALITY,
                },
            ),
        ];
        for (extension, format) in formats {
            for color_space in OutputColorSpace::ALL
                .into_iter()
                .filter(|&s| format.supports(s))
            {
                for gray in [false, true] {
                    let options = ExportOptions {
                        format,
                        color_space,
                        gray,
                    };
                    let name = format!("{format:?} {color_space:?} gray {gray}");
                    let path = dir.join(format!("out.{extension}"));
                    export(&ramp(), &options, Some(&metadata), &path, &[]).unwrap();

                    let file = read_back(&path);
                    assert_eq!(file.size, (16, 8), "{name}");
                    let bits = match format.depth() {
                        BitDepth::Eight => 8,
                        BitDepth::Sixteen => 16,
                    };
                    assert_eq!(file.samples, (if gray { 1 } else { 3 }, bits), "{name}");
                    let embedded = icc::output_profile(color_space, gray).unwrap();
                    assert_eq!(file.icc.as_deref(), Some(embedded), "{name}: profile");
                    let xmp = String::from_utf8(file.xmp.expect(&name)).unwrap();
                    assert!(
                        xmp.contains("<AnalogExif:ExposureNumber>7</AnalogExif:ExposureNumber>"),
                        "{name}: {xmp}"
                    );

                    let exif = exif::Reader::new()
                        .read_from_container(&mut std::io::BufReader::new(
                            File::open(&path).unwrap(),
                        ))
                        .unwrap();
                    let field = |tag| exif.get_field(tag, exif::In::PRIMARY).expect(&name);
                    assert_eq!(
                        field(exif::Tag::Make).display_value().to_string(),
                        "\"Nikon\"",
                        "{name}"
                    );
                    assert_eq!(
                        field(exif::Tag::PhotographicSensitivity).value.get_uint(0),
                        Some(400),
                        "{name}"
                    );
                }
            }
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn prophoto_needs_16_bits() {
        let path = test_dir("prophoto").join("out.jpg");
        for format in [
            ExportFormat::Jpeg { quality: 90 },
            ExportFormat::Png {
                depth: BitDepth::Eight,
            },
            ExportFormat::Tiff {
                depth: BitDepth::Eight,
                compression: TiffCompression::None,
            },
        ] {
            let options = ExportOptions {
                format,
                color_space: OutputColorSpace::ProPhoto,
                gray: false,
            };
            let result = export(&ramp(), &options, None, &path, &[]);
            assert!(
                matches!(result, Err(ExportError::Unsupported { .. })),
                "{format:?}"
            );
        }
        assert!(!path.exists());
    }

    /// Sampling factors (horizontal, vertical) of the components of a JPEG,
    /// from its start-of-frame segment.
    fn jpeg_sampling(path: &Path) -> Vec<(u8, u8)> {
        let bytes = fs::read(path).unwrap();
        let mut at = 2;
        while bytes[at + 1] != 0xC0 {
            at += 2 + usize::from(u16::from_be_bytes([bytes[at + 2], bytes[at + 3]]));
        }
        let components = usize::from(bytes[at + 9]);
        (0..components)
            .map(|index| bytes[at + 11 + 3 * index])
            .map(|factors| (factors >> 4, factors & 0x0F))
            .collect()
    }

    #[test]
    fn high_quality_jpeg_keeps_full_color_resolution() {
        let dir = test_dir("sampling");
        let path = dir.join("out.jpg");
        for (quality, luma) in [(89, (2, 2)), (90, (1, 1)), (100, (1, 1))] {
            let options = ExportOptions {
                format: ExportFormat::Jpeg { quality },
                ..ExportOptions::default()
            };
            export(&ramp(), &options, None, &path, &[]).unwrap();
            assert_eq!(
                jpeg_sampling(&path),
                [luma, (1, 1), (1, 1)],
                "quality {quality}"
            );
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn jpeg_quality_must_be_1_to_100() {
        let path = test_dir("quality").join("out.jpg");
        for quality in [0, 101] {
            let options = ExportOptions {
                format: ExportFormat::Jpeg { quality },
                ..ExportOptions::default()
            };
            let result = export(&ramp(), &options, None, &path, &[]);
            assert!(matches!(result, Err(ExportError::InvalidQuality(q)) if q == quality));
        }
    }

    #[test]
    fn dither_keeps_the_mean_and_is_repeatable() {
        // 100.3 steps: plain rounding gives 100 everywhere, a band edge.
        let value = 100.3 / 255.0;
        let image = LinearImage::try_new(100, 100, vec![value; 100 * 100 * CHANNELS]).unwrap();
        let samples = dither_u8(&image, 1);
        assert!(samples.iter().all(|&s| (99..=102).contains(&s)));
        let mean = samples.iter().map(|&s| f64::from(s)).sum::<f64>() / samples.len() as f64;
        assert!((mean - 100.3).abs() < 0.05, "{mean}");
        assert_eq!(samples, dither_u8(&image, 1));
        let ends = LinearImage::try_new(1, 1, vec![f32::NAN, -1.0, 2.0]).unwrap();
        let ends = dither_u8(&ends, 1);
        assert!(ends[0] <= 1 && ends[1] <= 1 && ends[2] >= 254, "{ends:?}");
    }

    #[test]
    fn failed_write_leaves_no_file() {
        let dir = test_dir("failed-write");
        let path = dir.join("out.tif");
        let result = write_atomic(&path, |writer| {
            std::io::Write::write_all(writer, b"partial data").unwrap();
            Err(ExportError::encode(&path, TiffError::IntSizeError))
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
            Err(ExportError::encode(&path, TiffError::IntSizeError))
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
        let result = export(
            &test_image(),
            &ExportOptions::default(),
            None,
            &same,
            &[&dir.join("flat.tif"), &source],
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
