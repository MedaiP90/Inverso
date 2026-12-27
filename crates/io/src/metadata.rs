//! EXIF block and XMP packet of the exported files, from the roll metadata.

use inverso_core::FilmType;
use inverso_project::{FilmFormat, RollMetadata};
use little_exif::exif_tag::ExifTag;
use little_exif::metadata::Metadata;

use crate::xmp::XmpProperties;

/// Text of the EXIF `Software` tag.
pub(crate) const SOFTWARE: &str = concat!("Inverso ", env!("CARGO_PKG_VERSION"));

/// Metadata of one exported frame, ready to embed in a TIFF, JPEG, or PNG
/// file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MetadataBlock {
    /// EXIF data as a TIFF structure (starts with "II*\0"), without the
    /// "Exif\0\0" prefix of a JPEG APP1 segment.
    pub exif: Vec<u8>,
    /// Full XMP packet.
    pub xmp: String,
}

/// The metadata that all frames of a roll share. Make it one time per roll,
/// then get the block of each frame with [`MetadataTemplate::frame`].
///
/// The camera that took the photos goes in `Make`/`Model`. The scanning
/// camera goes only in the XMP `Scanner` field: in `Make`/`Model`, catalog
/// software would show the wrong equipment.
#[derive(Clone, Debug)]
pub struct MetadataTemplate {
    exif: Metadata,
    xmp: XmpProperties,
    /// EXIF date text of the capture date that the user entered.
    capture_date: Option<String>,
}

impl MetadataTemplate {
    pub fn new(metadata: &RollMetadata, film: FilmType, format: FilmFormat) -> Self {
        Self {
            exif: roll_exif(metadata),
            xmp: roll_xmp(metadata, film, format),
            capture_date: metadata.photo_date(None),
        }
    }

    /// The block of one frame. `number` is the frame number on the roll.
    /// `scan_date` is the date of the scan file (EXIF date text): it is the
    /// photo date only when the user entered no capture date.
    pub fn frame(&self, number: u32, scan_date: Option<&str>) -> std::io::Result<MetadataBlock> {
        let mut exif = self.exif.clone();
        if let Some(date) = self.capture_date.as_deref().or(scan_date) {
            exif.set_tag(ExifTag::DateTimeOriginal(date.to_owned()));
        }
        let mut xmp = self.xmp.clone();
        xmp.text("AnalogExif:ExposureNumber", &number.to_string());
        Ok(MetadataBlock {
            exif: exif.encode()?,
            xmp: xmp.packet(),
        })
    }
}

/// EXIF tags that are the same for all frames. Empty values are not written.
fn roll_exif(metadata: &RollMetadata) -> Metadata {
    let mut exif = Metadata::new();
    let mut set_text = |tag: fn(String) -> ExifTag, value: &str| {
        if !value.is_empty() {
            exif.set_tag(tag(value.to_owned()));
        }
    };
    set_text(ExifTag::Make, &metadata.camera_make);
    set_text(ExifTag::Model, &metadata.camera_model);
    set_text(ExifTag::LensMake, &metadata.lens_make);
    set_text(ExifTag::LensModel, &metadata.lens_model);
    set_text(ExifTag::Artist, &metadata.author);
    set_text(ExifTag::Copyright, &metadata.copyright);
    // Catalog software does not show the XMP film fields, so the film stock
    // is also in the readable EXIF text fields.
    set_text(ExifTag::ImageDescription, &metadata.film_stock);
    set_text(ExifTag::Software, SOFTWARE);
    if !metadata.film_stock.is_empty() {
        exif.set_tag(ExifTag::UserComment(user_comment(&metadata.film_stock)));
    }
    if let Some(iso) = metadata.iso {
        // EXIF stores 65535 for larger values.
        let iso = u16::try_from(iso.get()).unwrap_or(u16::MAX);
        exif.set_tag(ExifTag::ISO(vec![iso]));
    }
    exif
}

/// XMP properties that are the same for all frames.
fn roll_xmp(metadata: &RollMetadata, film: FilmType, format: FilmFormat) -> XmpProperties {
    let mut xmp = XmpProperties::default();
    xmp.text("tiff:Make", &metadata.camera_make);
    xmp.text("tiff:Model", &metadata.camera_model);
    xmp.sequence("dc:creator", &metadata.author);
    xmp.default_language("dc:rights", &metadata.copyright);
    xmp.text("AnalogExif:Film", &metadata.film_stock);
    xmp.text("AnalogExif:DevelopProcess", &film.to_string());
    // In AnalogExif, "FilmType" is the film format ("135", "120", ...).
    xmp.text("AnalogExif:FilmType", film_size(format));
    xmp.text("AnalogExif:Lab", &metadata.lab);
    xmp.text(
        "AnalogExif:Scanner",
        metadata.scanning_device.as_deref().unwrap_or_default(),
    );
    xmp
}

/// The AnalogExif name of the film size.
fn film_size(format: FilmFormat) -> &'static str {
    match format {
        FilmFormat::Mm35 => "135",
        FilmFormat::Mm645 | FilmFormat::Mm66 | FilmFormat::Mm67 | FilmFormat::Mm69 => "120",
    }
}

/// EXIF `UserComment` value: an 8-byte character code, then the text.
/// Non-ASCII text is UTF-16 in the byte order of the block (little endian).
fn user_comment(text: &str) -> Vec<u8> {
    if text.is_ascii() {
        [b"ASCII\0\0\0".as_slice(), text.as_bytes()].concat()
    } else {
        let utf16 = text.encode_utf16().flat_map(u16::to_le_bytes);
        b"UNICODE\0".iter().copied().chain(utf16).collect()
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use exif::{Field, In, Tag, Value};

    use super::*;

    fn roll() -> RollMetadata {
        RollMetadata {
            camera_make: "Nikon".into(),
            camera_model: "FM2".into(),
            lens_make: "Nikon".into(),
            lens_model: "Nikkor 50mm f/1.4".into(),
            iso: NonZeroU32::new(400),
            film_stock: "Kodak Portra 400".into(),
            lab: "Lab & Co".into(),
            author: "Anna Rossi".into(),
            copyright: "© 2026 Anna Rossi".into(),
            capture_date: None,
            scanning_device: Some("Fujifilm X-T5".into()),
        }
    }

    fn read_exif(block: &MetadataBlock) -> exif::Exif {
        exif::Reader::new()
            .read_raw(block.exif.clone())
            .expect("EXIF block parses")
    }

    fn text(exif: &exif::Exif, tag: Tag) -> Option<String> {
        let field: &Field = exif.get_field(tag, In::PRIMARY)?;
        match &field.value {
            Value::Ascii(parts) => Some(String::from_utf8_lossy(&parts[0]).into_owned()),
            other => panic!("{tag} is not text: {other:?}"),
        }
    }

    fn user_comment_bytes(exif: &exif::Exif) -> Vec<u8> {
        match &exif.get_field(Tag::UserComment, In::PRIMARY).unwrap().value {
            Value::Undefined(bytes, _) => bytes.clone(),
            other => panic!("UserComment is not raw bytes: {other:?}"),
        }
    }

    fn all_exif_text(exif: &exif::Exif) -> String {
        exif.fields()
            .map(|field| field.display_value().to_string())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn exif_block_parses_back_with_the_roll_values() {
        let template = MetadataTemplate::new(&roll(), FilmType::C41, FilmFormat::Mm35);
        let block = template.frame(1, Some("2026:12:09 10:30:00")).unwrap();
        let exif = read_exif(&block);

        assert_eq!(text(&exif, Tag::Make).as_deref(), Some("Nikon"));
        assert_eq!(text(&exif, Tag::Model).as_deref(), Some("FM2"));
        assert_eq!(text(&exif, Tag::LensMake).as_deref(), Some("Nikon"));
        assert_eq!(
            text(&exif, Tag::LensModel).as_deref(),
            Some("Nikkor 50mm f/1.4")
        );
        assert_eq!(text(&exif, Tag::Artist).as_deref(), Some("Anna Rossi"));
        assert_eq!(
            text(&exif, Tag::Copyright).as_deref(),
            Some("© 2026 Anna Rossi")
        );
        assert_eq!(
            text(&exif, Tag::ImageDescription).as_deref(),
            Some("Kodak Portra 400")
        );
        assert_eq!(text(&exif, Tag::Software).as_deref(), Some(SOFTWARE));
        assert_eq!(
            text(&exif, Tag::DateTimeOriginal).as_deref(),
            Some("2026:12:09 10:30:00")
        );
        let iso = exif
            .get_field(Tag::PhotographicSensitivity, In::PRIMARY)
            .unwrap();
        assert_eq!(iso.value.get_uint(0), Some(400));
        assert_eq!(user_comment_bytes(&exif), b"ASCII\0\0\0Kodak Portra 400");
    }

    #[test]
    fn capture_date_replaces_the_scan_date() {
        let metadata = RollMetadata {
            capture_date: Some("2026-06-01".parse().unwrap()),
            ..roll()
        };
        let template = MetadataTemplate::new(&metadata, FilmType::C41, FilmFormat::Mm35);
        let exif = read_exif(&template.frame(1, Some("2026:12:09 10:30:00")).unwrap());
        assert_eq!(
            text(&exif, Tag::DateTimeOriginal).as_deref(),
            Some("2026:06:01 00:00:00")
        );
    }

    #[test]
    fn empty_roll_writes_only_the_software() {
        let template =
            MetadataTemplate::new(&RollMetadata::default(), FilmType::Bw, FilmFormat::Mm66);
        let block = template.frame(3, None).unwrap();
        let exif = read_exif(&block);
        assert_eq!(text(&exif, Tag::Software).as_deref(), Some(SOFTWARE));
        assert_eq!(text(&exif, Tag::Make), None);
        assert_eq!(text(&exif, Tag::DateTimeOriginal), None);
        assert!(!block.xmp.contains("<dc:"));
        assert!(
            block
                .xmp
                .contains("<AnalogExif:DevelopProcess>B&amp;W</AnalogExif:DevelopProcess>")
        );
        assert!(
            block
                .xmp
                .contains("<AnalogExif:FilmType>120</AnalogExif:FilmType>")
        );
        assert!(
            block
                .xmp
                .contains("<AnalogExif:ExposureNumber>3</AnalogExif:ExposureNumber>")
        );
    }

    #[test]
    fn scanning_camera_is_never_the_camera_of_the_photo() {
        // Without an analog camera, nothing must fall back to the scanner.
        let metadata = RollMetadata {
            camera_make: String::new(),
            camera_model: String::new(),
            ..roll()
        };
        let template = MetadataTemplate::new(&metadata, FilmType::C41, FilmFormat::Mm35);
        let block = template.frame(1, None).unwrap();
        let exif = read_exif(&block);

        assert_eq!(text(&exif, Tag::Make), None);
        assert_eq!(text(&exif, Tag::Model), None);
        assert!(!all_exif_text(&exif).contains("X-T5"));
        assert!(!block.xmp.contains("<tiff:"));
        assert_eq!(block.xmp.matches("Fujifilm X-T5").count(), 1);
        assert!(
            block
                .xmp
                .contains("<AnalogExif:Scanner>Fujifilm X-T5</AnalogExif:Scanner>")
        );
    }

    #[test]
    fn xmp_holds_the_roll_and_frame_values() {
        let template = MetadataTemplate::new(&roll(), FilmType::C41, FilmFormat::Mm35);
        let xmp = template.frame(12, None).unwrap().xmp;
        for expected in [
            "<tiff:Make>Nikon</tiff:Make>",
            "<tiff:Model>FM2</tiff:Model>",
            "<dc:creator><rdf:Seq><rdf:li>Anna Rossi</rdf:li></rdf:Seq></dc:creator>",
            "<rdf:li xml:lang=\"x-default\">© 2026 Anna Rossi</rdf:li>",
            "<AnalogExif:Film>Kodak Portra 400</AnalogExif:Film>",
            "<AnalogExif:DevelopProcess>C-41</AnalogExif:DevelopProcess>",
            "<AnalogExif:FilmType>135</AnalogExif:FilmType>",
            "<AnalogExif:Lab>Lab &amp; Co</AnalogExif:Lab>",
            "<AnalogExif:ExposureNumber>12</AnalogExif:ExposureNumber>",
        ] {
            assert!(xmp.contains(expected), "missing {expected} in\n{xmp}");
        }
    }

    #[test]
    fn non_ascii_user_comment_is_utf16() {
        let template = MetadataTemplate::new(
            &RollMetadata {
                film_stock: "Fomapan 100 – Črna".into(),
                ..roll()
            },
            FilmType::Bw,
            FilmFormat::Mm35,
        );
        let exif = read_exif(&template.frame(1, None).unwrap());
        let comment = user_comment_bytes(&exif);
        let (code, utf16_bytes) = comment.split_at(8);
        assert_eq!(code, b"UNICODE\0");
        let utf16: Vec<u16> = utf16_bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect();
        assert_eq!(String::from_utf16(&utf16).unwrap(), "Fomapan 100 – Črna");
        assert_eq!(
            text(&exif, Tag::ImageDescription).as_deref(),
            Some("Fomapan 100 – Črna")
        );
    }
}
