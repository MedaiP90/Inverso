//! Types for the files of the test dataset in `testdata/rolls/<roll-id>/`.
//!
//! The quality metrics and the developer tools read and write these files.
//! `testdata/README.md` describes the layout and the meaning of each field.

use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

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
    /// Quarter turn that makes the cropped image upright.
    pub orientation: Orientation,
    /// True if the image must be flipped horizontally to read correctly.
    pub mirrored: bool,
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

/// Clockwise quarter turn. Stored in JSON as the number of degrees.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "u16", into = "u16")]
pub enum Orientation {
    Deg0,
    Deg90,
    Deg180,
    Deg270,
}

impl Orientation {
    /// Returns the next quarter turn clockwise: 270 goes back to 0.
    #[must_use]
    pub fn turned_clockwise(self) -> Self {
        match self {
            Self::Deg0 => Self::Deg90,
            Self::Deg90 => Self::Deg180,
            Self::Deg180 => Self::Deg270,
            Self::Deg270 => Self::Deg0,
        }
    }
}

impl TryFrom<u16> for Orientation {
    type Error = String;

    fn try_from(degrees: u16) -> Result<Self, Self::Error> {
        match degrees {
            0 => Ok(Self::Deg0),
            90 => Ok(Self::Deg90),
            180 => Ok(Self::Deg180),
            270 => Ok(Self::Deg270),
            other => Err(format!(
                "orientation must be 0, 90, 180, or 270, not {other}"
            )),
        }
    }
}

impl From<Orientation> for u16 {
    fn from(orientation: Orientation) -> Self {
        match orientation {
            Orientation::Deg0 => 0,
            Orientation::Deg90 => 90,
            Orientation::Deg180 => 180,
            Orientation::Deg270 => 270,
        }
    }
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
                orientation: Orientation::Deg270,
                mirrored: true,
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
        };
        assert_eq!(round_trip("frame", &frame), frame);
    }

    #[test]
    fn orientation_is_stored_as_degrees() {
        let json = serde_json::to_string(&Orientation::Deg90).unwrap();
        assert_eq!(json, "90");
        assert!(serde_json::from_str::<Orientation>("45").is_err());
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
