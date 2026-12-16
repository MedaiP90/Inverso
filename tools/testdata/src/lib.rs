//! Types for the files of the test dataset in `testdata/rolls/<roll-id>/`.
//!
//! The quality metrics and the developer tools read and write these files.
//! `testdata/README.md` describes the layout and the meaning of each field.

use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};

use inverso_core::LinearImage;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tiff::ColorType;
use tiff::decoder::{Decoder, DecodingResult, Limits};

/// Schema version of all dataset files. Increase it when a format changes.
pub const SCHEMA_VERSION: u32 = 1;

/// Error when a dataset file cannot be read or written.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum TestdataError {
    #[error("cannot read or write {path}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("invalid JSON in {path}")]
    Json {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },

    #[error("{path} has schema version {found}, but this tool reads only version {SCHEMA_VERSION}")]
    SchemaVersion { path: PathBuf, found: u32 },

    #[error("cannot decode proxy {path}")]
    Tiff {
        path: PathBuf,
        #[source]
        source: tiff::TiffError,
    },

    #[error("proxy {path} is not a 16-bit RGB TIFF of the expected size")]
    ProxyFormat { path: PathBuf },
}

/// Metadata of one roll (`roll.json`). The user writes it by hand.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RollInfo {
    pub schema_version: u32,
    /// Film stock, for example "Kodak Portra 400".
    pub film: String,
    pub process: Process,
    /// Film format, for example "35mm" or "120 6x7".
    pub format: String,
    /// Camera that scanned the film, for example "Fujifilm X-T4".
    pub source_camera: String,
    #[serde(default)]
    pub notes: String,
}

/// Film process of a roll.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Process {
    #[serde(rename = "c41")]
    C41,
    #[serde(rename = "bw")]
    BlackAndWhite,
    #[serde(rename = "e6")]
    E6,
}

/// Sidecar of one proxy frame (`frames/<n>.json`). The proxy tool writes it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FrameInfo {
    pub schema_version: u32,
    /// File name of the full-resolution scan that the proxy comes from.
    pub source_file: String,
    /// Camera-to-XYZ matrix of the source, row-major.
    pub camera_to_xyz: [[f32; 3]; 3],
    /// Scan exposure from the metadata of the source, as the engine reads
    /// it. `None` if the source has none (older sidecars too).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exposure: Option<f32>,
}

/// Reference annotations of one roll (`annotations.json`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Annotations {
    pub schema_version: u32,
    pub frames: Vec<FrameAnnotation>,
}

/// Reference geometry of one frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FrameAnnotation {
    /// Frame number, the file stem of the proxy (for example "01").
    pub frame: String,
    pub crop: Crop,
    /// Fine rotation in degrees, positive = clockwise (y points down).
    pub rotation_deg: f32,
}

/// Crop rectangle in normalized coordinates (0.0–1.0) of the source image
/// before rotation.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Crop {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// Reads a dataset file and checks its schema version first.
///
/// # Errors
///
/// Returns an error if the file cannot be read, is not valid JSON for `T`,
/// or has a different schema version.
pub fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T, TestdataError> {
    /// Reads only the version, so an old file gives a clear version error
    /// and not a confusing field error.
    #[derive(Deserialize)]
    struct VersionProbe {
        schema_version: u32,
    }

    let text = std::fs::read_to_string(path).map_err(|source| TestdataError::Io {
        path: path.to_owned(),
        source,
    })?;
    let json_error = |source| TestdataError::Json {
        path: path.to_owned(),
        source,
    };
    let probe: VersionProbe = serde_json::from_str(&text).map_err(json_error)?;
    if probe.schema_version != SCHEMA_VERSION {
        return Err(TestdataError::SchemaVersion {
            path: path.to_owned(),
            found: probe.schema_version,
        });
    }
    serde_json::from_str(&text).map_err(json_error)
}

/// Writes a dataset file as pretty-printed JSON, so diffs stay readable.
///
/// # Errors
///
/// Returns an error if the file cannot be written.
pub fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<(), TestdataError> {
    let mut text = serde_json::to_string_pretty(value).map_err(|source| TestdataError::Json {
        path: path.to_owned(),
        source,
    })?;
    text.push('\n');
    std::fs::write(path, text).map_err(|source| TestdataError::Io {
        path: path.to_owned(),
        source,
    })
}

/// Reads a proxy image (`frames/<n>.tif`) as linear camera RGB.
///
/// Proxies have no ICC profile, so the general decoder would read them as
/// sRGB. This reader uses the values as they are. The camera matrix is in
/// the sidecar `frames/<n>.json`.
///
/// # Errors
///
/// Returns an error if the file cannot be read or is not a 16-bit RGB TIFF.
pub fn read_proxy(path: &Path) -> Result<LinearImage, TestdataError> {
    let file = File::open(path).map_err(|source| TestdataError::Io {
        path: path.to_owned(),
        source,
    })?;
    let tiff_error = |source| TestdataError::Tiff {
        path: path.to_owned(),
        source,
    };
    let mut decoder = Decoder::new(BufReader::new(file))
        .map_err(tiff_error)?
        .with_limits(Limits::unlimited());
    let (width, height) = decoder.dimensions().map_err(tiff_error)?;
    let format_error = || TestdataError::ProxyFormat {
        path: path.to_owned(),
    };
    if decoder.colortype().map_err(tiff_error)? != ColorType::RGB(16) {
        return Err(format_error());
    }
    let DecodingResult::U16(values) = decoder.read_image().map_err(tiff_error)? else {
        return Err(format_error());
    };
    let data = values
        .into_iter()
        .map(|value| f32::from(value) / f32::from(u16::MAX))
        .collect();
    LinearImage::try_new(width as usize, height as usize, data).map_err(|_| format_error())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("inverso-testdata-{name}.json"))
    }

    fn round_trip<T>(name: &str, value: &T) -> T
    where
        T: Serialize + DeserializeOwned,
    {
        let path = temp_path(name);
        write_json(&path, value).unwrap();
        let read = read_json(&path);
        std::fs::remove_file(&path).unwrap();
        read.unwrap()
    }

    fn sample_annotations() -> Annotations {
        Annotations {
            schema_version: SCHEMA_VERSION,
            frames: vec![FrameAnnotation {
                frame: "01".into(),
                crop: Crop {
                    x: 0.05,
                    y: 0.1,
                    width: 0.9,
                    height: 0.8,
                },
                rotation_deg: -0.35,
            }],
        }
    }

    #[test]
    fn annotations_round_trip() {
        let annotations = sample_annotations();
        assert_eq!(round_trip("annotations", &annotations), annotations);
    }

    #[test]
    fn roll_info_round_trip() {
        let roll = RollInfo {
            schema_version: SCHEMA_VERSION,
            film: "Kodak Portra 400".into(),
            process: Process::C41,
            format: "35mm".into(),
            source_camera: "Fujifilm X-T4".into(),
            notes: String::new(),
        };
        assert_eq!(round_trip("roll", &roll), roll);
    }

    #[test]
    fn frame_info_round_trip() {
        let frame = FrameInfo {
            schema_version: SCHEMA_VERSION,
            source_file: "DSCF0001.RAF".into(),
            camera_to_xyz: [[0.5, 0.3, 0.2], [0.2, 0.7, 0.1], [0.0, 0.1, 0.9]],
            exposure: Some(0.8),
        };
        assert_eq!(round_trip("frame", &frame), frame);
    }

    #[test]
    fn read_json_rejects_other_schema_version() {
        let path = temp_path("old-version");
        let mut annotations = sample_annotations();
        annotations.schema_version = SCHEMA_VERSION + 1;
        write_json(&path, &annotations).unwrap();

        let result = read_json::<Annotations>(&path);
        std::fs::remove_file(&path).unwrap();

        assert!(matches!(
            result,
            Err(TestdataError::SchemaVersion { found, .. }) if found == SCHEMA_VERSION + 1
        ));
    }
}
