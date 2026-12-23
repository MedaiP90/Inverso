//! Save and load of the project file `roll.inverso.toml`.

use std::fs;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::fringe_removal::FringeRemoval;
use crate::metadata::RollMetadata;
use crate::roll::Roll;

/// Usual file name of a project file, next to the scans of the roll.
pub const PROJECT_FILE_NAME: &str = "roll.inverso.toml";

/// Version of the project file format that this code writes and reads.
pub const SCHEMA_VERSION: u32 = 11;

/// Error of the project file save and load.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ProjectError {
    #[error("cannot access {path}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("{path} is not a valid project file")]
    Parse {
        path: PathBuf,
        #[source]
        source: toml::de::Error,
    },

    #[error("cannot write the project file {path}")]
    Serialize {
        path: PathBuf,
        #[source]
        source: toml::ser::Error,
    },

    #[error(
        "{path} has project format version {found}, but this version of Inverso reads only \
         version {SCHEMA_VERSION} or earlier; update Inverso to open it"
    )]
    UnsupportedVersion { path: PathBuf, found: u32 },
}

/// Content of the project file: the version, then the roll.
#[derive(Serialize, Deserialize)]
struct ProjectFile {
    schema_version: u32,
    #[serde(flatten)]
    roll: Roll,
}

/// Only the version, read first. Thus a newer file gives a clear version
/// error, not a parse error about a field that this version does not know.
#[derive(Deserialize)]
struct VersionHeader {
    schema_version: u32,
}

/// Writes `roll` to the project file `path`.
///
/// The file stores the scan paths relative to its folder, with `/` as
/// separator, so the roll folder can move. A path on another drive stays
/// absolute. The data goes to a temporary file first, so an error never
/// leaves a damaged project file.
///
/// # Errors
///
/// Returns an error if a path is not valid UTF-8 or if the file cannot be
/// written.
pub fn save(roll: &Roll, path: &Path) -> Result<(), ProjectError> {
    let io_error = |source| ProjectError::Io {
        path: path.to_owned(),
        source,
    };
    let dir = project_dir(path).map_err(io_error)?;
    let mut roll = roll.clone();
    for source in source_paths(&mut roll) {
        *source = relative_to(&std::path::absolute(&*source).map_err(io_error)?, &dir);
    }
    let file = ProjectFile {
        schema_version: SCHEMA_VERSION,
        roll,
    };
    let text = toml::to_string(&file).map_err(|source| ProjectError::Serialize {
        path: path.to_owned(),
        source,
    })?;
    let mut temp = path.as_os_str().to_owned();
    temp.push(".tmp");
    fs::write(&temp, text).map_err(io_error)?;
    fs::rename(&temp, path).map_err(|source| {
        let _ = fs::remove_file(&temp);
        io_error(source)
    })
}

/// Reads the project file `path`. The scan paths become absolute.
///
/// # Errors
///
/// Returns an error if the file cannot be read, if it is not a valid
/// project file, or if its format version is newer than [`SCHEMA_VERSION`].
pub fn load(path: &Path) -> Result<Roll, ProjectError> {
    let io_error = |source| ProjectError::Io {
        path: path.to_owned(),
        source,
    };
    let parse_error = |source| ProjectError::Parse {
        path: path.to_owned(),
        source,
    };
    let text = fs::read_to_string(path).map_err(io_error)?;
    let header: VersionHeader = toml::from_str(&text).map_err(parse_error)?;
    if header.schema_version > SCHEMA_VERSION {
        return Err(ProjectError::UnsupportedVersion {
            path: path.to_owned(),
            found: header.schema_version,
        });
    }
    let mut table: toml::Table = toml::from_str(&text).map_err(parse_error)?;
    migrate(&mut table, header.schema_version);
    let mut roll = table.try_into::<ProjectFile>().map_err(parse_error)?.roll;
    roll.fringe_removal = roll.fringe_removal.map(FringeRemoval::limited);
    let dir = project_dir(path).map_err(io_error)?;
    for source in source_paths(&mut roll) {
        *source = normalize(&dir.join(&*source));
    }
    Ok(roll)
}

/// Reads a roll metadata file: a TOML file with the keys of
/// [`RollMetadata`], for example `camera_make = "Nikon"`.
///
/// # Errors
///
/// Returns an error if the file cannot be read, or if it has an unknown key
/// or a value that is not valid (for example an ISO of 0 or a date that is
/// not YYYY-MM-DD).
pub fn load_metadata(path: &Path) -> Result<RollMetadata, ProjectError> {
    let text = fs::read_to_string(path).map_err(|source| ProjectError::Io {
        path: path.to_owned(),
        source,
    })?;
    toml::from_str(&text).map_err(|source| ProjectError::Parse {
        path: path.to_owned(),
        source,
    })
}

/// Changes the content of a project file of an older format `version` to
/// the current format.
fn migrate(file: &mut toml::Table, version: u32) {
    // Version 2 adds the frame geometry and the detection settings, and
    // version 3 the frame overrides and the roll corrections. Both add only
    // optional fields, so an older file keeps all its data: a stored
    // analysis stays valid, its frames have no detected crop and no
    // overrides. Older versions of Inverso refuse version 3, because their
    // save would drop the overrides. Version 4 adds B&W rolls: gray film
    // bases and end points, and the analysis key `negative` (`c41` before,
    // still read). Older versions refuse it, because they cannot read gray
    // values and would drop the analysis. Version 5 adds the dust removal:
    // the roll strength and the per-frame strength and manual spots. Older
    // versions refuse it, because their save would drop the manual spots.
    // Version 6 adds the frame mirror, and the frame orientation is now the
    // only turn (no automatic turn of a tall crop). Older versions refuse
    // it, because their save would drop the mirror. Version 7 removes the
    // roll and frame strengths of the old dust detection: the new defect
    // detection runs per frame on demand. An older file loads with these
    // strengths ignored (unknown fields are skipped; they do not map to the
    // new settings), and its manual spots stay. Older versions refuse it,
    // because they would read the missing strengths as off. Version 9 adds
    // the roll metadata (camera, lens, film, author, dates). An older file
    // loads with empty metadata. Older versions refuse it, because their
    // save would drop the metadata. Version 10 adds the last export
    // settings of the roll. An older file loads without them. Older versions
    // refuse it, because their save would drop them. Version 11 adds the
    // removal of the color fringes. An older file loads with it off. Older
    // versions refuse it, because their save would drop the setting.
    if version < SCHEMA_VERSION {
        file.insert("schema_version".into(), i64::from(SCHEMA_VERSION).into());
    }
}

/// Absolute folder of the project file.
fn project_dir(path: &Path) -> std::io::Result<PathBuf> {
    let absolute = normalize(&std::path::absolute(path)?);
    Ok(absolute
        .parent()
        .map_or(absolute.clone(), Path::to_path_buf))
}

/// All file paths in the roll.
fn source_paths(roll: &mut Roll) -> impl Iterator<Item = &mut PathBuf> {
    roll.flat_field
        .iter_mut()
        .chain(roll.frames.iter_mut().map(|frame| &mut frame.source))
}

/// Path of the absolute `path` relative to the absolute folder `base`, with
/// `/` as separator. Returns `path` if they have no common root.
fn relative_to(path: &Path, base: &Path) -> PathBuf {
    let path = normalize(path);
    let common = path
        .components()
        .zip(base.components())
        .take_while(|(a, b)| a == b)
        .count();
    if common == 0 {
        return path;
    }
    let ups = base.components().skip(common).map(|_| "..".to_owned());
    let downs = path
        .components()
        .skip(common)
        .map(|part| part.as_os_str().to_string_lossy().into_owned());
    PathBuf::from(ups.chain(downs).collect::<Vec<_>>().join("/"))
}

/// Removes `.` and `..` parts of an absolute path without file system
/// access, so equal paths compare equal.
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            // At the root, `..` stays at the root, as the file system does.
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use inverso_core::{
        ClassSettings, ColorShift, CurvePoint, DefectSettings, DensityRange, EndPoints, FilmBase,
        NegativeParams, NormRect, Sensitivity,
    };
    use inverso_detect::{ConfidenceFactors, DetectionFlag, FrameGeometry, RollMedians, Side};

    use super::*;
    use crate::roll::{
        AreaKind, CropOffset, DetectionArea, DustSpot, FilmFormat, Frame, FrameOverrides,
        ManualDust, Orientation,
    };
    use crate::{FilmType, RollMetadata};

    fn test_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("inverso-project-{name}"));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn analyzed_roll(dir: &Path) -> Roll {
        let mut roll = Roll::new(
            FilmType::C41,
            FilmFormat::Mm35,
            vec![
                Frame::new(1, dir.join("scans/001.raf")),
                Frame::new(2, dir.join("scans/002.raf")),
            ],
        );
        roll.flat_field = Some(dir.parent().unwrap().join("flat.raf"));
        roll.crop = Some(NormRect {
            x: 0.05,
            y: 0.1,
            width: 0.9,
            height: 0.8,
        });
        roll.rotation = -0.5;
        roll.curve.points.push(CurvePoint::new(0.3, 0.25));
        let crop = NormRect {
            x: 0.1,
            y: 0.12,
            width: 0.8,
            height: 0.75,
        };
        roll.frames[0].geometry = Some(FrameGeometry {
            angle_deg: 0.25,
            quad: [[0.1, 0.1], [0.9, 0.1], [0.9, 0.9], [0.1, 0.9]],
            crop,
            confidence: 0.5,
            confidence_factors: ConfidenceFactors {
                edge_strength: 1.0,
                edge_coverage: 0.9,
                aspect_ratio: 1.0,
                parallel_sides: 1.0,
                holder_limited: 1.0,
                weak_sides: 0.75,
            },
            flags: vec![
                DetectionFlag::WeakEdge(Side::Top),
                DetectionFlag::FarFromRollMedian,
            ],
            fallback_sides: vec![Side::Top],
        });
        roll.detect_params.min_gradient = 0.03;
        roll.detect_medians = Some(RollMedians {
            angle_deg: 0.2,
            crop,
            edges: [0.1, 0.12, 0.1, 0.1],
        });
        roll.crop_offset = Some(CropOffset {
            x: -0.01,
            width: 0.02,
            rotation: 0.1,
            ..CropOffset::default()
        });
        roll.frames[0].auto_end_points = Some(EndPoints::Rgb([DensityRange::new(0.05, 1.7); 3]));
        roll.end_points = Some(EndPoints::Rgb([DensityRange::new(0.12, 1.8); 3]));
        roll.frames[1].overrides = FrameOverrides {
            rotation: Some(0.3),
            crop: Some(crop),
            orientation: Some(Orientation::Cw90),
            mirror: true,
            exposure: Some(-0.25),
            temperature: Some(0.1),
            tint: Some(-0.1),
            film_base: Some(FilmBase::try_new([0.75, 0.5, 0.25]).unwrap()),
            end_points: Some(EndPoints::Rgb([DensityRange::new(0.2, 2.0); 3])),
            gray_world: Some(true),
            curve: Some(inverso_core::ToneCurve {
                filmic: inverso_core::FilmicCurve {
                    contrast: 2.5,
                    ..Default::default()
                },
                points: vec![CurvePoint::new(0.6, 0.7)],
            }),
            manual_dust: ManualDust {
                added: vec![DustSpot {
                    x: 0.4,
                    y: 0.6,
                    radius: 0.002,
                }],
                removed: vec![DustSpot {
                    x: 0.1,
                    y: 0.2,
                    radius: 0.001,
                }],
                areas: vec![DetectionArea {
                    kind: AreaKind::Exclude,
                    corners: [[0.1, 0.1], [0.5, 0.1], [0.5, 0.3], [0.1, 0.3]],
                }],
            },
            defects: Some(DefectSettings {
                hair: ClassSettings {
                    enabled: false,
                    sensitivity: Sensitivity::High,
                },
                ..DefectSettings::default()
            }),
        };
        roll.negative = Some(NegativeParams {
            film_base: FilmBase::try_new([0.8, 0.5, 0.3]).unwrap(),
            end_points: EndPoints::Rgb([
                DensityRange::new(0.1, 1.9),
                DensityRange::new(0.15, 2.1),
                DensityRange::new(0.2, 2.5),
            ]),
            reference_exposure: Some(0.004),
        });
        roll
    }

    #[test]
    fn save_then_load_gives_an_equal_roll() {
        let dir = test_dir("round-trip");
        let path = dir.join(PROJECT_FILE_NAME);
        let roll = analyzed_roll(&dir);

        save(&roll, &path).unwrap();
        let text = fs::read_to_string(&path).unwrap();

        assert!(text.starts_with("schema_version = 11\n"), "{text}");
        assert!(text.contains("orientation = \"cw90\""), "{text}");
        assert!(text.contains("mirror = true"), "{text}");
        assert!(
            text.contains("[[frames.overrides.manual_dust.added]]"),
            "{text}"
        );
        assert!(
            text.contains(
                "[frames.overrides.defects.hair]\nenabled = false\nsensitivity = \"high\""
            ),
            "{text}"
        );
        assert!(text.contains("source = \"scans/001.raf\""), "{text}");
        assert!(text.contains("flat_field = \"../flat.raf\""), "{text}");
        assert!(text.contains("rotation = -0.5"), "{text}");
        assert_eq!(load(&path).unwrap(), roll);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn version_1_file_loads_with_its_analysis() {
        let dir = test_dir("version-1");
        let path = dir.join(PROJECT_FILE_NAME);
        let text = "schema_version = 1\n\
            film = \"c41\"\n\
            format = \"35mm\"\n\
            rotation = 0.5\n\
            [crop]\nx = 0.1\ny = 0.1\nwidth = 0.8\nheight = 0.8\n\
            [c41]\nfilm_base = [0.8, 0.5, 0.3]\n\
            [[c41.end_points]]\nstart = 0.1\nend = 1.9\n\
            [[c41.end_points]]\nstart = 0.15\nend = 2.1\n\
            [[c41.end_points]]\nstart = 0.2\nend = 2.5\n\
            [[frames]]\nnumber = 1\nsource = \"scans/001.raf\"\n";
        fs::write(&path, text).unwrap();

        let roll = load(&path).unwrap();

        assert_eq!(roll.rotation, 0.5);
        assert!(roll.crop.is_some() && roll.negative.is_some());
        assert_eq!(roll.frames[0].source, dir.join("scans/001.raf"));
        assert_eq!(roll.frames[0].geometry, None);
        assert_eq!(roll.detect_params, inverso_detect::DetectParams::default());
        save(&roll, &path).unwrap();
        assert!(
            fs::read_to_string(&path)
                .unwrap()
                .starts_with("schema_version = 11\n")
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn version_2_file_loads_without_overrides() {
        let dir = test_dir("version-2");
        let path = dir.join(PROJECT_FILE_NAME);
        let text = "schema_version = 2\n\
            film = \"c41\"\n\
            format = \"35mm\"\n\
            [[frames]]\nnumber = 1\nsource = \"scans/001.raf\"\n";
        fs::write(&path, text).unwrap();

        let roll = load(&path).unwrap();

        assert!(roll.frames[0].overrides.is_empty());
        assert_eq!(roll.crop_offset, None);
        save(&roll, &path).unwrap();
        assert!(
            fs::read_to_string(&path)
                .unwrap()
                .starts_with("schema_version = 11\n")
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn version_6_file_drops_the_old_strengths_and_keeps_the_manual_spots() {
        let dir = test_dir("version-6");
        let path = dir.join(PROJECT_FILE_NAME);
        // The strengths of format 6 have no special case: the load skips
        // every unknown field, so stand-in names test the same path.
        let text = "schema_version = 6\n\
            film = \"c41\"\n\
            format = \"35mm\"\n\
            old_roll_strength = \"medium\"\n\
            [[frames]]\nnumber = 1\nsource = \"scans/001.raf\"\n\
            [frames.overrides]\nold_frame_strength = \"high\"\n\
            [[frames.overrides.manual_dust.added]]\nx = 0.4\ny = 0.6\nradius = 0.002\n";
        fs::write(&path, text).unwrap();

        let roll = load(&path).unwrap();

        let added = &roll.frames[0].overrides.manual_dust.added;
        assert_eq!(added.len(), 1);
        assert_eq!(added[0].x, 0.4);
        save(&roll, &path).unwrap();
        let saved = fs::read_to_string(&path).unwrap();
        assert!(saved.starts_with("schema_version = 11\n"), "{saved}");
        assert!(!saved.contains("old_roll_strength"), "{saved}");
        assert!(!saved.contains("old_frame_strength"), "{saved}");
        assert!(
            saved.contains("[[frames.overrides.manual_dust.added]]"),
            "{saved}"
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn metadata_survives_save_and_load() {
        let dir = test_dir("metadata");
        let path = dir.join(PROJECT_FILE_NAME);
        let mut roll = Roll::new(FilmType::C41, FilmFormat::Mm35, Vec::new());
        roll.metadata = RollMetadata {
            camera_make: "Nikon".into(),
            camera_model: "FM2".into(),
            lens_make: "Nikon".into(),
            lens_model: "50mm f/1.4".into(),
            iso: NonZeroU32::new(400),
            film_stock: "Kodak Portra 400".into(),
            lab: "Local lab".into(),
            author: "A. Photographer".into(),
            copyright: "CC BY 4.0".into(),
            capture_date: Some("1998-07-04".parse().unwrap()),
            scanning_device: Some("Fujifilm X-T5".into()),
        };

        save(&roll, &path).unwrap();

        assert_eq!(load(&path).unwrap().metadata, roll.metadata);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn version_8_file_loads_with_empty_metadata() {
        let dir = test_dir("version-8");
        let path = dir.join(PROJECT_FILE_NAME);
        fs::write(
            &path,
            "schema_version = 8\nfilm = \"c41\"\nformat = \"35mm\"\n",
        )
        .unwrap();

        let roll = load(&path).unwrap();

        assert_eq!(roll.metadata, RollMetadata::default());
        save(&roll, &path).unwrap();
        let saved = fs::read_to_string(&path).unwrap();
        assert!(!saved.contains("[metadata]"), "{saved}");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn metadata_file_gives_the_metadata() {
        let dir = test_dir("metadata-file");
        let path = dir.join("metadata.toml");
        fs::write(
            &path,
            "camera_make = \"Nikon\"\niso = 400\ncapture_date = \"1998-07-04\"\n",
        )
        .unwrap();

        let metadata = load_metadata(&path).unwrap();

        assert_eq!(metadata.camera_make, "Nikon");
        assert_eq!(metadata.iso, NonZeroU32::new(400));
        assert_eq!(metadata.capture_date.unwrap().to_string(), "1998-07-04");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn metadata_file_refuses_unknown_keys_and_bad_values() {
        let dir = test_dir("metadata-file-bad");
        let path = dir.join("metadata.toml");
        for text in [
            "camera = \"Nikon FM2\"\n",
            "iso = 0\n",
            "capture_date = \"04/07/1998\"\n",
        ] {
            fs::write(&path, text).unwrap();
            assert!(
                matches!(load_metadata(&path), Err(ProjectError::Parse { .. })),
                "{text:?} must be refused"
            );
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn overrides_write_only_the_set_fields() {
        let dir = test_dir("overrides");
        let path = dir.join(PROJECT_FILE_NAME);
        let mut roll = Roll::new(
            FilmType::C41,
            FilmFormat::Mm35,
            vec![
                Frame::new(1, dir.join("1.raf")),
                Frame::new(2, dir.join("2.raf")),
            ],
        );
        roll.frames[1].overrides.exposure = Some(0.5);

        save(&roll, &path).unwrap();
        let text = fs::read_to_string(&path).unwrap();

        let (_, overrides) = text.split_once("[frames.overrides]\n").unwrap();
        // `mirror = false` and `defects = None` are not written.
        assert_eq!(overrides.trim(), "exposure = 0.5", "{text}");
        assert_eq!(text.matches("overrides").count(), 1, "{text}");
        assert_eq!(load(&path).unwrap(), roll);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn last_export_survives_round_trip() {
        let dir = test_dir("last-export");
        let path = dir.join(PROJECT_FILE_NAME);
        let mut roll = Roll::new(
            FilmType::C41,
            FilmFormat::Mm35,
            vec![Frame::new(1, dir.join("a.tif"))],
        );
        roll.last_export = Some(toml::from_str("format = \"jpeg\"\nfolder = \"/out\"\n").unwrap());

        save(&roll, &path).unwrap();

        assert_eq!(load(&path).unwrap(), roll);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn fringe_removal_survives_round_trip() {
        let dir = test_dir("fringe-removal");
        let path = dir.join(PROJECT_FILE_NAME);
        let mut roll = Roll::new(FilmType::C41, FilmFormat::Mm35, vec![]);
        roll.fringe_removal = Some(FringeRemoval {
            enabled: false,
            shift: ColorShift {
                red: -0.00122,
                blue: 0.00124,
            },
            shift_amount: 1.5,
            fringe_amount: 0.25,
        });

        save(&roll, &path).unwrap();

        assert_eq!(load(&path).unwrap(), roll);
        fs::remove_dir_all(dir).unwrap();
    }

    /// Loads a project file with the given lines in `[fringe_removal]`.
    fn load_fringe_removal(name: &str, lines: &str) -> FringeRemoval {
        let dir = test_dir(name);
        let path = dir.join(PROJECT_FILE_NAME);
        let text = format!(
            "schema_version = 11\nfilm = \"c41\"\nformat = \"35mm\"\n\
             [fringe_removal]\nenabled = true\n{lines}"
        );
        fs::write(&path, text).unwrap();
        let setting = load(&path).unwrap().fringe_removal.unwrap();
        fs::remove_dir_all(dir).unwrap();
        setting
    }

    #[test]
    fn load_limits_the_fringe_amounts_to_their_range() {
        let high = load_fringe_removal(
            "fringe-high",
            "shift_amount = 5.0\nfringe_amount = 5.0\nshift = { red = 0.001, blue = 0.0 }\n",
        );
        assert_eq!((high.shift_amount, high.fringe_amount), (2.0, 1.0));

        let low = load_fringe_removal(
            "fringe-low",
            "shift_amount = -1.0\nfringe_amount = -1.0\nshift = { red = 0.001, blue = 0.0 }\n",
        );
        assert_eq!((low.shift_amount, low.fringe_amount), (0.0, 0.0));
    }

    #[test]
    fn load_replaces_fringe_values_that_are_not_finite() {
        let setting = load_fringe_removal(
            "fringe-not-finite",
            "shift_amount = nan\nfringe_amount = inf\nshift = { red = nan, blue = 0.001 }\n",
        );

        let expected = FringeRemoval::new(ColorShift {
            red: 0.0,
            blue: 0.001,
        });
        assert_eq!(setting, expected);
    }

    #[test]
    fn version_10_file_loads_without_fringe_removal() {
        let dir = test_dir("version-10");
        let path = dir.join(PROJECT_FILE_NAME);
        fs::write(
            &path,
            "schema_version = 10\nfilm = \"c41\"\nformat = \"35mm\"\n",
        )
        .unwrap();

        assert_eq!(load(&path).unwrap().fringe_removal, None);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn roll_without_analysis_survives_round_trip() {
        let dir = test_dir("not-analyzed");
        let path = dir.join(PROJECT_FILE_NAME);
        let roll = Roll::new(FilmType::C41, FilmFormat::Mm35, vec![]);

        save(&roll, &path).unwrap();

        assert_eq!(load(&path).unwrap(), roll);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn load_refuses_a_newer_schema_version() {
        let dir = test_dir("future");
        let path = dir.join(PROJECT_FILE_NAME);
        fs::write(&path, "schema_version = 12\nnew_field = true\n").unwrap();

        let result = load(&path);

        assert!(
            matches!(
                result,
                Err(ProjectError::UnsupportedVersion { found: 12, .. })
            ),
            "{result:?}"
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn load_refuses_an_invalid_film_base() {
        let dir = test_dir("bad-base");
        let path = dir.join(PROJECT_FILE_NAME);
        save(&analyzed_roll(&dir), &path).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        fs::write(
            &path,
            text.replace("film_base = [0.8,", "film_base = [-0.8,"),
        )
        .unwrap();

        assert!(matches!(load(&path), Err(ProjectError::Parse { .. })));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn bw_roll_stores_gray_values_and_its_settings() {
        let dir = test_dir("bw");
        let path = dir.join(PROJECT_FILE_NAME);
        let mut roll = Roll::new(
            FilmType::Bw,
            FilmFormat::Mm35,
            vec![Frame::new(1, dir.join("1.raf"))],
        );
        roll.bw_source = inverso_core::BwSource::Green;
        roll.bw_output = crate::BwOutput::Rgb;
        roll.frames[0].overrides.film_base = Some(FilmBase::try_gray(0.45).unwrap());
        roll.negative = Some(NegativeParams {
            film_base: FilmBase::try_gray(0.5).unwrap(),
            end_points: EndPoints::Gray(DensityRange::new(0.1, 1.4)),
            reference_exposure: None,
        });

        save(&roll, &path).unwrap();
        let text = fs::read_to_string(&path).unwrap();

        for expected in [
            "film = \"bw\"",
            "bw_source = \"green\"",
            "bw_output = \"rgb\"",
            "film_base = 0.5",
            "film_base = 0.45",
            "[negative.end_points]",
        ] {
            assert!(text.contains(expected), "{expected} is not in {text}");
        }
        assert_eq!(load(&path).unwrap(), roll);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn relative_to_goes_up_and_down() {
        let base = Path::new("/rolls/a");
        assert_eq!(
            relative_to(Path::new("/rolls/b/x.raf"), base),
            Path::new("../b/x.raf")
        );
        assert_eq!(
            relative_to(Path::new("/rolls/a/./x.raf"), base),
            Path::new("x.raf")
        );
    }
}
