//! Loads the proxies of one roll, and reads and writes its `annotations.json`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, ensure};
use iced::widget::image;
use inverso_app::preview::to_rgba_preview;
use inverso_testdata::{Annotations, FrameAnnotation, Process, RollInfo, SCHEMA_VERSION};

/// Annotations of a roll, by frame name. The map keeps the frames sorted,
/// so the saved file has a stable order and git diffs stay small.
pub type AnnotationMap = BTreeMap<String, FrameAnnotation>;

/// One proxy, ready for display.
#[derive(Clone, Debug)]
pub struct Frame {
    /// File stem of the proxy, for example "01".
    pub name: String,
    pub image: image::Handle,
    pub width: u32,
    pub height: u32,
}

/// The proxies of one roll and the path of its annotations file.
#[derive(Clone, Debug)]
pub struct Roll {
    pub annotations_path: PathBuf,
    pub frames: Vec<Frame>,
}

impl Roll {
    /// Reads `roll.json` and decodes all proxies in `frames/`, sorted by name.
    ///
    /// # Errors
    ///
    /// Returns an error if `roll.json` is missing or invalid, if a proxy
    /// cannot be decoded, or if the roll has no proxies.
    pub fn load(roll_dir: &Path) -> anyhow::Result<Self> {
        let info: RollInfo = inverso_testdata::read_json(&roll_dir.join("roll.json"))?;
        let negative = info.process != Process::E6;

        let frames_dir = roll_dir.join("frames");
        let mut paths: Vec<PathBuf> = std::fs::read_dir(&frames_dir)
            .with_context(|| format!("cannot read {}", frames_dir.display()))?
            .map(|entry| entry.map(|entry| entry.path()))
            .collect::<Result<_, _>>()?;
        paths.retain(|path| path.extension().is_some_and(|ext| ext == "tif"));
        paths.sort();
        ensure!(!paths.is_empty(), "no proxies in {}", frames_dir.display());

        let frames = paths
            .iter()
            .map(|path| {
                load_frame(path, negative)
                    .with_context(|| format!("cannot load {}", path.display()))
            })
            .collect::<anyhow::Result<_>>()?;
        Ok(Self {
            annotations_path: roll_dir.join("annotations.json"),
            frames,
        })
    }
}

/// Decodes one proxy and makes its gamma preview. A negative is inverted,
/// so the user can see the image content.
fn load_frame(path: &Path, negative: bool) -> anyhow::Result<Frame> {
    let decoded = inverso_engine::load_frame(path)?;
    let mut preview = to_rgba_preview(&decoded.image);
    if negative {
        invert_rgb(&mut preview.pixels);
    }
    Ok(Frame {
        name: path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default(),
        image: image::Handle::from_rgba(preview.width, preview.height, preview.pixels),
        width: preview.width,
        height: preview.height,
    })
}

/// Inverts the color channels of RGBA pixels. Alpha does not change.
fn invert_rgb(rgba: &mut [u8]) {
    for pixel in rgba.as_chunks_mut::<4>().0 {
        for value in &mut pixel[..3] {
            *value = u8::MAX - *value;
        }
    }
}

/// Reads the annotations file. A missing file gives an empty map.
///
/// # Errors
///
/// Returns an error if the file exists but cannot be read or parsed.
pub fn load_annotations(path: &Path) -> anyhow::Result<AnnotationMap> {
    if !path.exists() {
        return Ok(AnnotationMap::new());
    }
    let annotations: Annotations = inverso_testdata::read_json(path)?;
    Ok(annotations
        .frames
        .into_iter()
        .map(|frame| (frame.frame.clone(), frame))
        .collect())
}

/// Writes all annotations, sorted by frame name.
///
/// # Errors
///
/// Returns an error if the file cannot be written.
pub fn save_annotations(path: &Path, annotations: &AnnotationMap) -> anyhow::Result<()> {
    let file = Annotations {
        schema_version: SCHEMA_VERSION,
        frames: annotations.values().cloned().collect(),
    };
    inverso_testdata::write_json(path, &file)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use inverso_testdata::{Crop, Orientation};

    use super::*;

    fn annotation(frame: &str) -> FrameAnnotation {
        FrameAnnotation {
            frame: frame.into(),
            crop: Crop {
                x: 0.1,
                y: 0.2,
                width: 0.7,
                height: 0.6,
            },
            rotation_deg: 0.5,
            orientation: Orientation::Deg0,
            mirrored: false,
        }
    }

    #[test]
    fn load_change_save_load_keeps_the_data() {
        let path = std::env::temp_dir().join("inverso-annotate-round-trip.json");
        let mut annotations: AnnotationMap = ["02", "01"]
            .into_iter()
            .map(|name| (name.to_owned(), annotation(name)))
            .collect();
        save_annotations(&path, &annotations).unwrap();

        let mut loaded = load_annotations(&path).unwrap();
        assert_eq!(loaded, annotations);
        let changed = loaded.get_mut("02").unwrap();
        changed.orientation = changed.orientation.turned_clockwise();
        changed.mirrored = true;
        changed.crop.width = 0.5;
        annotations.clone_from(&loaded);
        save_annotations(&path, &loaded).unwrap();

        let reloaded = load_annotations(&path);
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(reloaded.unwrap(), annotations);
        assert!(text.find("\"01\"").unwrap() < text.find("\"02\"").unwrap());
    }

    #[test]
    fn missing_file_gives_no_annotations() {
        let path = std::env::temp_dir().join("inverso-annotate-missing.json");
        assert!(load_annotations(&path).unwrap().is_empty());
    }

    #[test]
    fn invert_rgb_keeps_alpha() {
        let mut pixels = vec![0, 100, 255, 200];
        invert_rgb(&mut pixels);
        assert_eq!(pixels, vec![255, 155, 0, 200]);
    }
}
