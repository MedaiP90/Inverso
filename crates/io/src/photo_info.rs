//! EXIF data that the print of a digital photo keeps from its source file.

use std::io;
use std::path::Path;

use little_exif::exif_tag::ExifTag;
use little_exif::metadata::Metadata;
use little_exif::rational::{iR64, uR64};
use rawler::decoders::RawDecodeParams;
use rawler::exif::Exif;
use rawler::formats::tiff::{
    GenericTiffReader, IFD, Rational, SRational, Value, reader::TiffReader,
};
use rawler::rawsource::RawSource;
use rawler::tags::ExifTag as SourceTag;

use crate::decode::{detect_kind, read_file};
use crate::metadata::SOFTWARE;
use crate::raster::{jpeg_exif_block, png_exif_block, tiff_part};
use crate::xmp::XmpProperties;
use crate::{DecodeError, MetadataBlock, SourceKind};

/// Length of an EXIF date, for example "2026:12:09 10:30:00".
const DATE_LEN: usize = 19;

/// The camera, the lens, the exposure, the date, and the author of a digital
/// photo. A field that the file does not have is empty.
///
/// It has no GPS position: a published photo must not show a private place. It
/// also has nothing that describes the pixels or the file of the source, such as
/// the orientation, the color space, a thumbnail, or a maker note, because these
/// are wrong for the print.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PhotoInfo {
    make: Option<String>,
    model: Option<String>,
    lens_make: Option<String>,
    lens_model: Option<String>,
    captured: Option<CaptureTime>,
    exposure_time: Option<Rational>,
    f_number: Option<Rational>,
    iso: Option<u16>,
    focal_length: Option<Rational>,
    focal_length_35mm: Option<u16>,
    exposure_compensation: Option<SRational>,
    flash: Option<u16>,
    artist: Option<String>,
    copyright: Option<String>,
    description: Option<String>,
}

/// The time of the photo as EXIF texts.
#[derive(Clone, Debug, PartialEq)]
struct CaptureTime {
    date: String,
    /// Offset from UTC, for example "+02:00".
    offset: Option<String>,
    /// Fraction of a second, for example "45" for 0.45 s.
    subseconds: Option<String>,
}

/// Reads the [`PhotoInfo`] of a digital photo without a decode of its pixels.
/// Missing or broken metadata gives empty fields.
///
/// # Errors
///
/// Returns an error if the file cannot be read.
pub fn read_photo_info(path: &Path) -> Result<PhotoInfo, DecodeError> {
    let bytes = read_file(path)?;
    let info = match detect_kind(path, &bytes) {
        SourceKind::Tiff => PhotoInfo::from_tiff(&bytes),
        SourceKind::Jpeg => jpeg_exif_block(&bytes).and_then(|exif| PhotoInfo::from_tiff(&exif)),
        SourceKind::Png => png_exif_block(&bytes).and_then(|exif| PhotoInfo::from_tiff(&exif)),
        SourceKind::Raw | SourceKind::Dng => PhotoInfo::from_raw(&bytes),
    };
    Ok(info.unwrap_or_default())
}

impl PhotoInfo {
    /// Reads TIFF-structured data: a TIFF file, or the EXIF block of a JPEG or
    /// PNG file.
    fn from_tiff(bytes: &[u8]) -> Option<Self> {
        let reader = GenericTiffReader::new_with_buffer(tiff_part(bytes), 0, 0, None).ok()?;
        let root = reader.root_ifd();
        Some(Self {
            make: text_tag(root, SourceTag::Make),
            model: text_tag(root, SourceTag::Model),
            ..Self::from_exif(Exif::new(root).unwrap_or_default()).with_extra_tags(root)
        })
    }

    fn from_raw(bytes: &[u8]) -> Option<Self> {
        let source = RawSource::new_from_slice(bytes);
        let decoder = rawler::get_decoder(&source).ok()?;
        let metadata = decoder
            .raw_metadata(&source, &RawDecodeParams::default())
            .ok()?;
        let info = Self {
            make: non_empty(Some(metadata.make)),
            model: non_empty(Some(metadata.model)),
            ..Self::from_exif(metadata.exif)
        };
        // shortcut: a RAW file without a TIFF structure (CR3) loses its description and its 35 mm focal length; read
        // them from its own boxes if a user needs them.
        let block = fujifilm_exif_block(bytes);
        let tiff = tiff_part(block.as_deref().unwrap_or(bytes));
        Some(match GenericTiffReader::new_with_buffer(tiff, 0, 0, None) {
            Ok(reader) => info.with_extra_tags(reader.root_ifd()),
            Err(_) => info,
        })
    }

    /// All fields that the EXIF type of the decoder has.
    fn from_exif(exif: Exif) -> Self {
        let iso = exif
            .iso_speed_ratings
            // EXIF stores 65535 for larger values.
            .or_else(|| Some(u16::try_from(exif.iso_speed?).unwrap_or(u16::MAX)))
            .filter(|iso| *iso > 0);
        Self {
            make: None,
            model: None,
            captured: CaptureTime::from_exif(&exif),
            lens_make: non_empty(exif.lens_make),
            lens_model: non_empty(exif.lens_model),
            exposure_time: exif.exposure_time.filter(is_positive),
            // A manual lens gives 0/0 or 0/1.
            f_number: exif.fnumber.filter(is_positive),
            iso,
            focal_length: exif.focal_length.filter(is_positive),
            focal_length_35mm: None,
            exposure_compensation: exif.exposure_bias.filter(|value| value.d != 0),
            flash: exif.flash,
            artist: non_empty(exif.artist),
            copyright: non_empty(exif.copyright),
            description: None,
        }
    }

    /// Adds the tags that the EXIF type of the decoder does not have.
    fn with_extra_tags(self, root: &IFD) -> Self {
        let exif = root.get_sub_ifd(SourceTag::ExifOffset);
        let focal_length_35mm = exif
            .and_then(|exif| exif.get_entry(SourceTag::FocalLengthIn35mmFormat))
            .and_then(|entry| match &entry.value {
                Value::Short(values) => values.first().copied(),
                _ => None,
            })
            // 0 means unknown.
            .filter(|length| *length > 0);
        Self {
            focal_length_35mm,
            description: text_tag(root, SourceTag::ImageDescription),
            ..self
        }
    }

    /// The metadata of a print of this photo. `simulation` describes the
    /// simulated film. It goes only in the description: the photo was not made on
    /// film, so no field for a real film gets it.
    ///
    /// # Errors
    ///
    /// Returns an error if the EXIF block cannot be encoded.
    pub fn print_metadata(&self, simulation: &str) -> io::Result<MetadataBlock> {
        let description = match &self.description {
            Some(source) => format!("{source}; {simulation}"),
            None => simulation.to_owned(),
        };
        Ok(MetadataBlock {
            exif: self.exif(&description).encode()?,
            xmp: self.xmp(&description).packet(),
        })
    }

    fn exif(&self, description: &str) -> Metadata {
        let captured = self.captured.as_ref();
        let offset = captured.and_then(|time| time.offset.clone());
        let subseconds = captured.and_then(|time| time.subseconds.clone());
        let tags = [
            Some(ExifTag::ImageDescription(description.to_owned())),
            Some(ExifTag::Software(SOFTWARE.to_owned())),
            // The pixels are already turned: the value of the source would turn them two times.
            Some(ExifTag::Orientation(vec![1])),
            self.make.clone().map(ExifTag::Make),
            self.model.clone().map(ExifTag::Model),
            self.lens_make.clone().map(ExifTag::LensMake),
            self.lens_model.clone().map(ExifTag::LensModel),
            captured.map(|time| ExifTag::DateTimeOriginal(time.date.clone())),
            offset.map(ExifTag::OffsetTimeOriginal),
            subseconds.map(ExifTag::SubSecTimeOriginal),
            self.exposure_time
                .map(|v| ExifTag::ExposureTime(unsigned(v))),
            self.f_number.map(|v| ExifTag::FNumber(unsigned(v))),
            self.iso.map(|iso| ExifTag::ISO(vec![iso])),
            self.focal_length.map(|v| ExifTag::FocalLength(unsigned(v))),
            self.focal_length_35mm
                .map(|length| ExifTag::FocalLengthIn35mmFormat(vec![length])),
            self.exposure_compensation
                .map(|v| ExifTag::ExposureCompensation(signed(v))),
            self.flash.map(|flash| ExifTag::Flash(vec![flash])),
            self.artist.clone().map(ExifTag::Artist),
            self.copyright.clone().map(ExifTag::Copyright),
        ];
        let mut exif = Metadata::new();
        for tag in tags.into_iter().flatten() {
            exif.set_tag(tag);
        }
        exif
    }

    fn xmp(&self, description: &str) -> XmpProperties {
        let text = |field: &Option<String>| field.clone().unwrap_or_default();
        let mut xmp = XmpProperties::default();
        xmp.text("tiff:Make", &text(&self.make));
        xmp.text("tiff:Model", &text(&self.model));
        xmp.sequence("dc:creator", &text(&self.artist));
        xmp.default_language("dc:rights", &text(&self.copyright));
        xmp.default_language("dc:description", description);
        xmp
    }
}

impl CaptureTime {
    /// The first valid date, with the offset and the subseconds that belong to it.
    fn from_exif(exif: &Exif) -> Option<Self> {
        let times = [
            (
                &exif.date_time_original,
                &exif.offset_time_original,
                &exif.sub_sec_time_original,
            ),
            (
                &exif.create_date,
                &exif.offset_time_digitized,
                &exif.sub_sec_time_digitized,
            ),
            (&exif.modify_date, &exif.offset_time, &exif.sub_sec_time),
        ];
        times.into_iter().find_map(|(date, offset, subseconds)| {
            Some(Self {
                date: date.clone().filter(|date| is_date(date))?,
                offset: non_empty(offset.clone()),
                subseconds: non_empty(subseconds.clone()),
            })
        })
    }
}

/// A camera without a set clock writes zeros or spaces.
fn is_date(text: &str) -> bool {
    text.len() == DATE_LEN && text.bytes().any(|byte| matches!(byte, b'1'..=b'9'))
}

fn is_positive(value: &Rational) -> bool {
    value.n > 0 && value.d > 0
}

fn unsigned(value: Rational) -> Vec<uR64> {
    vec![uR64 {
        nominator: value.n,
        denominator: value.d,
    }]
}

fn signed(value: SRational) -> Vec<iR64> {
    vec![iR64 {
        nominator: value.n,
        denominator: value.d,
    }]
}

fn text_tag(directory: &IFD, tag: SourceTag) -> Option<String> {
    let entry = directory.get_entry(tag)?;
    non_empty(entry.value.as_string().cloned())
}

/// `text` without outer spaces, or `None` if nothing is left.
fn non_empty(text: Option<String>) -> Option<String> {
    let text = text?.trim().to_owned();
    (!text.is_empty()).then_some(text)
}

/// The EXIF block of a Fujifilm RAF file, which is in its JPEG preview. `None`
/// for all other files.
fn fujifilm_exif_block(bytes: &[u8]) -> Option<Vec<u8>> {
    /// Position of the big-endian offset and length of the preview.
    const PREVIEW_POINTER: usize = 84;

    if !bytes.starts_with(b"FUJIFILMCCD-RAW") {
        return None;
    }
    let number = |position: usize| {
        let field = bytes.get(position..position + 4)?;
        usize::try_from(u32::from_be_bytes(field.try_into().ok()?)).ok()
    };
    let start = number(PREVIEW_POINTER)?;
    let end = start.checked_add(number(PREVIEW_POINTER + 4)?)?;
    jpeg_exif_block(bytes.get(start..end)?)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use exif::{In, Tag, Value as ReadValue};
    use inverso_core::LinearImage;

    use super::*;
    use crate::{BitDepth, ExportFormat, ExportOptions, TiffCompression, export};

    const SIMULATION: &str = "Film simulation: Film on Paper (spektrafilm)";

    const FORMATS: [ExportFormat; 5] = [
        ExportFormat::Tiff {
            depth: BitDepth::Eight,
            compression: TiffCompression::None,
        },
        ExportFormat::Tiff {
            depth: BitDepth::Sixteen,
            compression: TiffCompression::Deflate,
        },
        ExportFormat::Png {
            depth: BitDepth::Eight,
        },
        ExportFormat::Png {
            depth: BitDepth::Sixteen,
        },
        ExportFormat::Jpeg { quality: 90 },
    ];

    fn test_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("inverso-io-photo-info-{name}"));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(path: &Path, format: ExportFormat, metadata: Option<&MetadataBlock>) {
        let image = LinearImage::try_new(6, 4, vec![0.5; 6 * 4 * 3]).unwrap();
        let options = ExportOptions {
            format,
            ..ExportOptions::default()
        };
        export(&image, &options, metadata, path, &[]).unwrap();
    }

    fn ratio(nominator: u32, denominator: u32) -> Vec<uR64> {
        vec![uR64 {
            nominator,
            denominator,
        }]
    }

    /// The metadata of a camera file: all fields that a print keeps, and fields
    /// that it must not keep.
    fn camera_metadata() -> MetadataBlock {
        let mut exif = Metadata::new();
        for tag in [
            ExifTag::Make("Camera Make".into()),
            ExifTag::Model("Camera Model".into()),
            ExifTag::LensMake("Lens Make".into()),
            ExifTag::LensModel("Lens 35mm f/2".into()),
            ExifTag::DateTimeOriginal("2026:08:18 10:30:05".into()),
            ExifTag::OffsetTimeOriginal("+02:00".into()),
            ExifTag::SubSecTimeOriginal("45".into()),
            ExifTag::ExposureTime(ratio(1, 250)),
            ExifTag::FNumber(ratio(28, 10)),
            ExifTag::ISO(vec![400]),
            ExifTag::FocalLength(ratio(35, 1)),
            ExifTag::FocalLengthIn35mmFormat(vec![52]),
            ExifTag::ExposureCompensation(vec![iR64 {
                nominator: -2,
                denominator: 3,
            }]),
            ExifTag::Flash(vec![16]),
            ExifTag::Artist("Anna Rossi".into()),
            ExifTag::Copyright("© 2026 Anna Rossi".into()),
            ExifTag::ImageDescription("A white caravan".into()),
            ExifTag::Orientation(vec![6]),
            ExifTag::ColorSpace(vec![2]),
            ExifTag::MakerNote(b"private".to_vec()),
            ExifTag::GPSLatitudeRef("N".into()),
            ExifTag::GPSLatitude([ratio(45, 1), ratio(4, 1), ratio(0, 1)].concat()),
        ] {
            exif.set_tag(tag);
        }
        MetadataBlock {
            exif: exif.encode().unwrap(),
            xmp: XmpProperties::default().packet(),
        }
    }

    /// Reads the EXIF data of an exported file with a second EXIF library.
    fn read_exif(path: &Path) -> exif::Exif {
        let mut file = std::io::BufReader::new(fs::File::open(path).unwrap());
        exif::Reader::new().read_from_container(&mut file).unwrap()
    }

    fn shown(exif: &exif::Exif, tag: Tag) -> Option<String> {
        let field = exif.get_field(tag, In::PRIMARY)?;
        Some(match &field.value {
            ReadValue::Ascii(texts) => String::from_utf8(texts[0].clone()).unwrap(),
            value => value.display_as(tag).to_string(),
        })
    }

    #[test]
    fn each_format_keeps_the_fields_of_each_source_format() {
        let dir = test_dir("formats");
        for (index, format) in FORMATS.into_iter().enumerate() {
            let extension = format.extension();
            let source = dir.join(format!("source-{index}.{extension}"));
            write(&source, format, Some(&camera_metadata()));
            let metadata = read_photo_info(&source)
                .unwrap()
                .print_metadata(SIMULATION)
                .unwrap();
            let print = dir.join(format!("print-{index}.{extension}"));
            write(&print, format, Some(&metadata));

            let exif = read_exif(&print);
            let expected = [
                (Tag::Make, "Camera Make"),
                (Tag::Model, "Camera Model"),
                (Tag::LensMake, "Lens Make"),
                (Tag::LensModel, "Lens 35mm f/2"),
                (Tag::DateTimeOriginal, "2026:08:18 10:30:05"),
                (Tag::OffsetTimeOriginal, "+02:00"),
                (Tag::SubSecTimeOriginal, "45"),
                (Tag::ExposureTime, "1/250"),
                (Tag::FNumber, "2.8"),
                (Tag::PhotographicSensitivity, "400"),
                (Tag::FocalLength, "35"),
                (Tag::FocalLengthIn35mmFilm, "52"),
                (Tag::Artist, "Anna Rossi"),
                (Tag::Copyright, "© 2026 Anna Rossi"),
                (Tag::Software, SOFTWARE),
            ];
            for (tag, value) in expected {
                assert_eq!(
                    shown(&exif, tag).as_deref(),
                    Some(value),
                    "{tag} {format:?}"
                );
            }
            let number = |tag| exif.get_field(tag, In::PRIMARY).unwrap().value.get_uint(0);
            assert_eq!(number(Tag::Orientation), Some(1), "{format:?}");
            assert_eq!(number(Tag::Flash), Some(16), "{format:?}");
            let ReadValue::SRational(compensation) = &exif
                .get_field(Tag::ExposureBiasValue, In::PRIMARY)
                .unwrap()
                .value
            else {
                panic!("the exposure compensation is a signed ratio");
            };
            assert_eq!((compensation[0].num, compensation[0].denom), (-2, 3));
            let description = format!("A white caravan; {SIMULATION}");
            assert_eq!(
                shown(&exif, Tag::ImageDescription),
                Some(description.clone())
            );
            for dropped in [Tag::ColorSpace, Tag::MakerNote, Tag::GPSLatitude] {
                assert!(exif.get_field(dropped, In::PRIMARY).is_none(), "{dropped}");
            }
            assert!(exif.fields().all(|field| field.ifd_num == In::PRIMARY));

            let bytes = fs::read(&print).unwrap();
            let file = String::from_utf8_lossy(&bytes);
            assert!(file.contains(&format!("x-default\">{description}</rdf:li>")));
            assert!(file.contains("<dc:creator><rdf:Seq><rdf:li>Anna Rossi<"));
            assert!(!file.contains("<AnalogExif:"));
        }
    }

    #[test]
    fn a_source_without_exif_gives_only_the_simulation() {
        let dir = test_dir("empty");
        for format in FORMATS {
            let source = dir.join(format!("source.{}", format.extension()));
            write(&source, format, None);

            let info = read_photo_info(&source).unwrap();

            assert_eq!(info, PhotoInfo::default(), "{format:?}");
            let metadata = info.print_metadata(SIMULATION).unwrap();
            let exif = exif::Reader::new().read_raw(metadata.exif).unwrap();
            assert_eq!(
                shown(&exif, Tag::ImageDescription).as_deref(),
                Some(SIMULATION)
            );
            assert_eq!(
                exif.fields().count(),
                3,
                "description, software, orientation"
            );
        }
    }

    #[test]
    fn values_that_mean_unknown_are_not_kept() {
        let zero = Rational { n: 0, d: 0 };
        let info = PhotoInfo::from_exif(Exif {
            fnumber: Some(zero),
            focal_length: Some(Rational { n: 0, d: 1 }),
            iso_speed_ratings: Some(0),
            exposure_bias: Some(SRational { n: 0, d: 1 }),
            lens_model: Some("   ".into()),
            date_time_original: Some("0000:00:00 00:00:00".into()),
            create_date: Some("2026:08:18 10:30:05".into()),
            offset_time_original: Some("+01:00".into()),
            offset_time_digitized: Some("+02:00".into()),
            ..Exif::default()
        });

        assert_eq!(
            (info.f_number, info.focal_length, info.iso),
            (None, None, None)
        );
        assert_eq!(info.lens_model, None);
        // No compensation is a real value.
        assert!(info.exposure_compensation.is_some());
        let captured = info.captured.unwrap();
        assert_eq!(captured.date, "2026:08:18 10:30:05");
        assert_eq!(captured.offset.as_deref(), Some("+02:00"));
    }

    #[test]
    #[ignore = "needs a RAW file in the INVERSO_TEST_RAW environment variable"]
    fn a_raw_file_gives_its_camera_and_exposure() {
        let path = std::env::var("INVERSO_TEST_RAW").expect("INVERSO_TEST_RAW is set");
        let info = read_photo_info(Path::new(&path)).unwrap();
        println!("{info:#?}");
        assert!(info.make.is_some() && info.model.is_some());
        assert!(info.captured.is_some() && info.exposure_time.is_some());
    }
}
