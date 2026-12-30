//! Entry point that selects the decoder from the file content.

use std::fmt;
use std::fs;
use std::io::Read;
use std::path::Path;

use inverso_core::CameraImage;
use rawler::exif::Exif;
use rawler::formats::tiff::reader::TiffReader;
use rawler::formats::tiff::{GenericTiffReader, Value};
use rawler::tags::{DngTag, TiffCommonTag};

use crate::{DecodeError, ExifOrientation, raster, raw};

/// Kind of the input file, found from its content.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum SourceKind {
    Raw,
    Dng,
    Tiff,
    Jpeg,
    /// Only for digital photos. The functions for film scans refuse it.
    Png,
}

/// White balance that the decoder applies to RAW and DNG data.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub enum WhiteBalance {
    /// Fixed multipliers of the camera model for D65 light. All files of one
    /// camera get the same values, so use it for film scans.
    #[default]
    Daylight,
    /// The values that the camera stored for the light of the scene. Use it
    /// for digital photos.
    AsShot,
}

/// Problem in the input that does not stop the decode. Show it to the user.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum DecodeWarning {
    /// The file has no ICC profile, so the decoder used sRGB.
    MissingIccProfile,
    /// A JPEG file: the camera applied its tone curve before the decoder.
    CameraToneCurve,
    /// The RAW file has no valid "as shot" white balance, so the decoder
    /// used daylight.
    MissingAsShotWhiteBalance,
}

impl fmt::Display for DecodeWarning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::MissingIccProfile => "no ICC profile: sRGB is assumed",
            Self::CameraToneCurve => "lower quality: the camera already applied its tone curve",
            Self::MissingAsShotWhiteBalance => {
                "no white balance from the camera: daylight is assumed"
            }
        };
        f.write_str(text)
    }
}

/// EXIF data of the scanning device. Later steps keep it as "scanning
/// device" metadata, never as the camera of the photo.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SourceInfo {
    pub make: Option<String>,
    pub model: Option<String>,
    /// EXIF date text, for example "2026:12:09 10:30:00".
    pub capture_date: Option<String>,
    /// Relative exposure of the scan (see [`scan_exposure`]); `None` if the
    /// file has no exposure time.
    pub exposure: Option<f32>,
}

impl SourceInfo {
    /// Make and model of the scanning device as one text, for example
    /// "Fujifilm X-T5". A model that already starts with the make keeps
    /// the make only one time.
    pub fn scanning_device(&self) -> Option<String> {
        match (self.make.as_deref(), self.model.as_deref()) {
            (Some(make), Some(model)) if model.to_lowercase().starts_with(&make.to_lowercase()) => {
                Some(model.to_owned())
            }
            (Some(make), Some(model)) => Some(format!("{make} {model}")),
            (Some(single), None) | (None, Some(single)) => Some(single.to_owned()),
            (None, None) => None,
        }
    }
}

/// Relative exposure of a scan: exposure time × ISO / f-number².
///
/// Scans of one roll with auto exposure have different exposures, so the
/// same film base has a different level in each file. Values of one camera
/// can be compared; the unit has no meaning. A missing or invalid ISO or
/// f-number counts as 1 (a manual lens gives no f-number).
pub(crate) fn scan_exposure(exif: &Exif) -> Option<f32> {
    let ratio = |value: Option<rawler::formats::tiff::Rational>| {
        value
            .filter(|value| value.d != 0)
            .map(|value| value.n as f32 / value.d as f32)
            .filter(|value| *value > 0.0)
    };
    let time = ratio(exif.exposure_time)?;
    let iso = exif
        .iso_speed_ratings
        .map(u32::from)
        .or(exif.iso_speed)
        .filter(|iso| *iso > 0)
        .map_or(1.0, |iso| iso as f32);
    let f_number = ratio(exif.fnumber).unwrap_or(1.0);
    Some(time * iso / (f_number * f_number))
}

/// One decoded input file.
#[derive(Clone, Debug, PartialEq)]
pub struct DecodedFrame {
    pub camera_image: CameraImage,
    pub kind: SourceKind,
    /// Multipliers that the decoder applied to camera RGB. The camera matrix
    /// fits the balanced data: it changes (1, 1, 1) to the D65 white. All 1.0
    /// for TIFF, JPEG, and PNG.
    pub white_balance: [f32; 3],
    pub warnings: Vec<DecodeWarning>,
    /// Orientation from the EXIF data. The decoder does not turn the pixels.
    pub orientation: ExifOrientation,
    pub source_info: SourceInfo,
}

/// Decodes a film scan (RAW, DNG, TIFF, or JPEG) into linear RGB with its
/// matrix to XYZ (D65 white). RAW data gets the daylight white balance; use
/// [`decode_photo`] for a digital photo.
///
/// The file content selects the decoder. The extension is used only to
/// tell a plain TIFF from a TIFF-based camera RAW file (NEF, CR2, ARW, …).
///
/// # Errors
///
/// Returns an error if the file cannot be read, has an unsupported format
/// or camera, or is damaged. A PNG file is an unsupported format.
pub fn decode(path: &Path) -> Result<DecodedFrame, DecodeError> {
    let bytes = read_file(path)?;
    let kind = scan_kind(path, &bytes)?;
    decode_bytes(path, &bytes, kind, WhiteBalance::default())
}

/// Decodes a digital photo like [`decode`], with a choice of the white
/// balance for RAW and DNG files. It also reads PNG files. The other
/// formats ignore `white_balance`, because their colors are final.
///
/// # Errors
///
/// Returns the same errors as [`decode`], but accepts PNG files.
pub fn decode_photo(path: &Path, white_balance: WhiteBalance) -> Result<DecodedFrame, DecodeError> {
    let bytes = read_file(path)?;
    decode_bytes(path, &bytes, detect_kind(path, &bytes), white_balance)
}

pub(crate) fn read_file(path: &Path) -> Result<Vec<u8>, DecodeError> {
    fs::read(path).map_err(|source| DecodeError::Io {
        path: path.to_owned(),
        source,
    })
}

fn decode_bytes(
    path: &Path,
    bytes: &[u8],
    kind: SourceKind,
    white_balance: WhiteBalance,
) -> Result<DecodedFrame, DecodeError> {
    let frame = match kind {
        SourceKind::Jpeg => raster::decode_jpeg(path, bytes),
        SourceKind::Tiff => raster::decode_tiff(path, bytes),
        SourceKind::Png => raster::decode_png(path, bytes),
        SourceKind::Raw | SourceKind::Dng => raw::decode_raw(path, bytes, kind, white_balance),
    }?;
    for warning in &frame.warnings {
        tracing::warn!(path = %path.display(), "{warning}");
    }
    Ok(frame)
}

/// Reads only the metadata of an input file (make, model, date, exposure),
/// without a decode of its pixels. Missing or broken metadata gives empty
/// fields.
///
/// # Errors
///
/// Returns an error if the file cannot be read.
pub fn read_source_info(path: &Path) -> Result<SourceInfo, DecodeError> {
    let bytes = read_file(path)?;
    Ok(match detect_kind(path, &bytes) {
        SourceKind::Tiff => source_info_from_tiff(&bytes),
        SourceKind::Jpeg => raster::jpeg_source_info(&bytes),
        SourceKind::Png => raster::png_source_info(&bytes),
        SourceKind::Raw | SourceKind::Dng => raw::raw_source_info(&bytes),
    })
}

/// Finds the kind of a film scan from its first bytes, without a decode,
/// so that many files can be checked fast (for example at roll import).
///
/// A file without JPEG or TIFF magic bytes is a RAW file only if its
/// extension is a known camera RAW extension. A DNG file whose first image
/// directory is not near the start can be reported as [`SourceKind::Raw`].
///
/// # Errors
///
/// Returns an error if the file cannot be read or is not of a supported format.
/// A PNG file is not supported for film scans.
pub fn probe(path: &Path) -> Result<SourceKind, DecodeError> {
    probe_as(path, scan_kind)
}

/// Finds the kind of a digital photo like [`probe`], but accepts PNG files.
///
/// # Errors
///
/// Returns an error if the file cannot be read or is not of a supported format.
pub fn probe_photo(path: &Path) -> Result<SourceKind, DecodeError> {
    probe_as(path, |path, bytes| Ok(detect_kind(path, bytes)))
}

/// Reads the start of the file `path` and gives it to `find_kind`.
fn probe_as(
    path: &Path,
    find_kind: impl FnOnce(&Path, &[u8]) -> Result<SourceKind, DecodeError>,
) -> Result<SourceKind, DecodeError> {
    // Enough for the first image directory of a TIFF or DNG file.
    const HEADER_LEN: u64 = 64 * 1024;

    let io_error = |source| DecodeError::Io {
        path: path.to_owned(),
        source,
    };
    let mut header = Vec::new();
    fs::File::open(path)
        .and_then(|file| file.take(HEADER_LEN).read_to_end(&mut header))
        .map_err(io_error)?;
    let kind = find_kind(path, &header)?;
    if kind == SourceKind::Raw && !has_raw_extension(path) {
        return Err(DecodeError::unsupported_format(
            path,
            "not an image file of a known format",
        ));
    }
    Ok(kind)
}

/// Finds the kind of a film scan. Refuses PNG, which is only for digital photos.
fn scan_kind(path: &Path, bytes: &[u8]) -> Result<SourceKind, DecodeError> {
    match detect_kind(path, bytes) {
        SourceKind::Png => Err(DecodeError::unsupported_format(
            path,
            "a film scan cannot be a PNG file",
        )),
        kind => Ok(kind),
    }
}

pub(crate) fn detect_kind(path: &Path, bytes: &[u8]) -> SourceKind {
    const TIFF_MAGIC: [&[u8]; 4] = [b"II*\0", b"MM\0*", b"II+\0", b"MM\0+"];

    if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        return SourceKind::Jpeg;
    }
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return SourceKind::Png;
    }
    if !TIFF_MAGIC.iter().any(|magic| bytes.starts_with(magic)) {
        return SourceKind::Raw;
    }
    let is_dng = GenericTiffReader::new_with_buffer(bytes, 0, 0, None)
        .is_ok_and(|reader| reader.root_ifd().get_entry(DngTag::DNGVersion).is_some());
    if is_dng {
        SourceKind::Dng
    } else if has_tiff_extension(path) {
        SourceKind::Tiff
    } else {
        SourceKind::Raw
    }
}

/// Returns `true` if the file extension is one of a film scan that
/// [`decode`] can read: TIFF, JPEG, DNG, or a camera RAW format. PNG is not
/// in this list; for digital photos use [`has_photo_extension`].
pub fn has_supported_extension(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|ext| ext.to_str()) else {
        return false;
    };
    ["tif", "tiff", "jpg", "jpeg"]
        .iter()
        .chain(rawler::decoders::supported_extensions())
        .any(|known| ext.eq_ignore_ascii_case(known))
}

/// Returns `true` if the file extension is one of a digital photo that
/// [`decode_photo`] can read: all formats of film scans, and PNG.
pub fn has_photo_extension(path: &Path) -> bool {
    has_supported_extension(path)
        || path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
}

/// Returns `true` if the file name starts with a dot. Hidden files are never
/// scans or photos: for example the `._*` metadata files that macOS writes
/// next to each file on non-Apple drives.
pub fn is_hidden(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| name.to_string_lossy().starts_with('.'))
}

fn has_raw_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            rawler::decoders::supported_extensions()
                .iter()
                .any(|known| ext.eq_ignore_ascii_case(known))
        })
}

fn has_tiff_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("tif") || ext.eq_ignore_ascii_case("tiff"))
}

/// Reads the orientation tag from TIFF-structured data: a TIFF file or an
/// EXIF block. Missing or broken data gives no change.
pub(crate) fn orientation_from_tiff(bytes: &[u8]) -> ExifOrientation {
    let tag = GenericTiffReader::new_with_buffer(bytes, 0, 0, None)
        .ok()
        .and_then(|reader| {
            match &reader
                .root_ifd()
                .get_entry(TiffCommonTag::Orientation)?
                .value
            {
                Value::Short(values) => values.first().copied(),
                _ => None,
            }
        });
    ExifOrientation::from_tag(tag)
}

/// Reads make, model, and date from TIFF-structured data: a TIFF file or
/// the EXIF block of a JPEG or PNG file. Missing or broken data gives empty fields.
pub(crate) fn source_info_from_tiff(bytes: &[u8]) -> SourceInfo {
    let Ok(reader) = GenericTiffReader::new_with_buffer(bytes, 0, 0, None) else {
        return SourceInfo::default();
    };
    let root = reader.root_ifd();
    let text = |tag: TiffCommonTag| {
        root.get_entry(tag)
            .and_then(|entry| entry.value.as_string())
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
    };
    let exif = Exif::new(root).unwrap_or_default();
    SourceInfo {
        make: text(TiffCommonTag::Make),
        model: text(TiffCommonTag::Model),
        exposure: scan_exposure(&exif),
        capture_date: exif
            .date_time_original
            .or(exif.create_date)
            .or(exif.modify_date),
    }
}

#[cfg(test)]
mod tests {
    use rawler::formats::tiff::Rational;

    use super::*;

    #[test]
    fn scanning_device_joins_make_and_model_once() {
        let info = |make: Option<&str>, model: Option<&str>| SourceInfo {
            make: make.map(str::to_owned),
            model: model.map(str::to_owned),
            ..SourceInfo::default()
        };
        let device = |make, model| info(make, model).scanning_device();
        assert_eq!(
            device(Some("Fujifilm"), Some("X-T5")).as_deref(),
            Some("Fujifilm X-T5")
        );
        assert_eq!(
            device(Some("Canon"), Some("Canon EOS R5")).as_deref(),
            Some("Canon EOS R5")
        );
        assert_eq!(device(None, Some("X-T5")).as_deref(), Some("X-T5"));
        assert_eq!(device(None, None), None);
    }

    #[test]
    fn scan_exposure_is_time_times_iso_over_f_number_squared() {
        let exif = Exif {
            exposure_time: Some(Rational { n: 1, d: 250 }),
            iso_speed_ratings: Some(200),
            fnumber: Some(Rational { n: 4, d: 1 }),
            ..Exif::default()
        };
        assert_eq!(scan_exposure(&exif), Some(200.0 / 250.0 / 16.0));
    }

    #[test]
    fn scan_exposure_counts_a_missing_iso_or_f_number_as_one() {
        // A manual lens writes the f-number 0/0.
        let exif = Exif {
            exposure_time: Some(Rational { n: 1, d: 100 }),
            fnumber: Some(Rational { n: 0, d: 0 }),
            ..Exif::default()
        };
        assert_eq!(scan_exposure(&exif), Some(0.01));
        assert_eq!(scan_exposure(&Exif::default()), None);
    }

    #[test]
    fn detect_kind_uses_content_before_extension() {
        let jpeg = [0xff, 0xd8, 0xff, 0xe0];
        assert_eq!(detect_kind(Path::new("scan.tif"), &jpeg), SourceKind::Jpeg);
        assert_eq!(
            detect_kind(Path::new("scan.RAF"), b"FUJIFILMCCD-RAW "),
            SourceKind::Raw
        );
    }

    #[test]
    fn probe_reads_content_and_rejects_unknown_files() {
        let dir = std::env::temp_dir().join(format!("inverso-probe-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = |name: &str, bytes: &[u8]| {
            let path = dir.join(name);
            fs::write(&path, bytes).unwrap();
            path
        };
        let jpeg = [0xff, 0xd8, 0xff, 0xe0];
        assert_eq!(probe(&file("a.tif", &jpeg)).unwrap(), SourceKind::Jpeg);
        assert_eq!(probe(&file("b.tif", b"II*\0")).unwrap(), SourceKind::Tiff);
        assert_eq!(probe(&file("c.RAF", b"FUJIFILM")).unwrap(), SourceKind::Raw);
        assert!(matches!(
            probe(&file("d.jpg", b"text")),
            Err(DecodeError::UnsupportedFormat { .. })
        ));
        assert!(matches!(
            probe(&dir.join("missing.tif")),
            Err(DecodeError::Io { .. })
        ));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn supported_extension_ignores_case_and_rejects_others() {
        for name in ["a.tif", "a.TIFF", "a.jpeg", "a.RAF", "a.dng", "a.nef"] {
            assert!(has_supported_extension(Path::new(name)), "{name}");
        }
        for name in ["a.txt", "roll.inverso.toml", "noext"] {
            assert!(!has_supported_extension(Path::new(name)), "{name}");
            assert!(!has_photo_extension(Path::new(name)), "{name}");
        }
    }

    #[test]
    fn png_extension_is_only_for_photos() {
        for name in ["a.png", "a.PNG"] {
            assert!(has_photo_extension(Path::new(name)), "{name}");
            assert!(!has_supported_extension(Path::new(name)), "{name}");
        }
        assert!(has_photo_extension(Path::new("a.RAF")));
    }

    #[test]
    fn png_file_decodes_as_a_photo_but_not_as_a_scan() {
        // The wrong extension checks that the content decides.
        let path = std::env::temp_dir().join(format!("inverso-png-{}.tif", std::process::id()));
        image::RgbImage::new(2, 2)
            .save_with_format(&path, image::ImageFormat::Png)
            .unwrap();
        let photo = decode_photo(&path, WhiteBalance::AsShot);
        let scan = decode(&path);
        let probed = probe(&path);
        fs::remove_file(&path).unwrap();

        assert_eq!(photo.unwrap().kind, SourceKind::Png);
        for error in [scan.unwrap_err(), probed.unwrap_err()] {
            assert!(
                matches!(error, DecodeError::UnsupportedFormat { .. }),
                "{error:?}"
            );
        }
    }

    #[test]
    fn detect_kind_uses_extension_only_for_tiff_containers() {
        let tiff = b"II*\0\x08\0\0\0\0\0\0\0\0\0";
        assert_eq!(detect_kind(Path::new("scan.TIF"), tiff), SourceKind::Tiff);
        assert_eq!(detect_kind(Path::new("scan.nef"), tiff), SourceKind::Raw);
    }

    #[test]
    fn decode_reports_missing_file_as_io_error() {
        let result = decode(Path::new("does-not-exist.raf"));
        assert!(matches!(result, Err(DecodeError::Io { .. })));
    }

    #[test]
    fn decode_reports_unknown_content_as_unsupported_format() {
        let path = std::env::temp_dir().join("inverso-decode-unknown.bin");
        fs::write(&path, b"not an image at all").unwrap();
        let result = decode(&path);
        fs::remove_file(&path).unwrap();

        let error = result.unwrap_err();
        assert!(
            matches!(error, DecodeError::UnsupportedFormat { .. }),
            "{error:?}"
        );
        assert!(
            error.to_string().contains("inverso-decode-unknown.bin"),
            "{error}"
        );
    }
}
