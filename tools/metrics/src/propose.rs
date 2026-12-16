//! `propose`: writes the detection output as the start of the reference
//! annotations of each roll that has none.

use std::path::PathBuf;

use inverso_engine::FrameGeometry;
use inverso_testdata::{Annotations, Crop, FrameAnnotation, SCHEMA_VERSION, write_json};

use crate::dataset::{DatasetRoll, load_rolls};

/// Writes `annotations.json` for each roll in `rolls_dirs` without one. An
/// existing file is never changed, because it can hold the user's review.
///
/// # Errors
///
/// Returns an error if a roll cannot be read or a file cannot be written.
pub fn run(rolls_dirs: &[PathBuf]) -> anyhow::Result<()> {
    for roll in load_rolls(rolls_dirs)? {
        let path = roll.annotations_path();
        if path.exists() {
            println!("{}: skipped, annotations.json exists", roll.id);
            continue;
        }
        let (detection, _) = roll.detect()?;
        let annotations = to_annotations(&roll, &detection.frames);
        write_json(&path, &annotations)?;
        println!(
            "{}: proposed {} of {} frames",
            roll.id,
            annotations.frames.len(),
            roll.proxies.len()
        );
    }
    Ok(())
}

/// Converts the detected geometries to annotations. A frame without a
/// geometry is left out, so the annotation tool shows it as not annotated.
fn to_annotations(roll: &DatasetRoll, geometries: &[Option<FrameGeometry>]) -> Annotations {
    let frames = geometries
        .iter()
        .enumerate()
        .filter_map(|(index, geometry)| {
            let geometry = geometry.as_ref()?;
            Some(FrameAnnotation {
                frame: roll.frame_name(index),
                crop: Crop {
                    x: geometry.crop.x,
                    y: geometry.crop.y,
                    width: geometry.crop.width,
                    height: geometry.crop.height,
                },
                rotation_deg: geometry.angle_deg,
            })
        })
        .collect();
    Annotations {
        schema_version: SCHEMA_VERSION,
        frames,
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use inverso_core::NormRect;
    use inverso_engine::ConfidenceFactors;
    use inverso_testdata::{Process, RollInfo};

    use super::*;

    fn geometry(angle_deg: f32) -> FrameGeometry {
        FrameGeometry {
            angle_deg,
            quad: [[0.0; 2]; 4],
            crop: NormRect {
                x: 0.1,
                y: 0.2,
                width: 0.7,
                height: 0.6,
            },
            confidence: 1.0,
            confidence_factors: ConfidenceFactors {
                edge_strength: 1.0,
                edge_coverage: 1.0,
                aspect_ratio: 1.0,
                parallel_sides: 1.0,
                holder_limited: 1.0,
                weak_sides: 1.0,
            },
            flags: Vec::new(),
            fallback_sides: Vec::new(),
        }
    }

    #[test]
    fn frames_without_geometry_are_left_out() {
        let roll = DatasetRoll {
            id: "roll".into(),
            dir: PathBuf::new(),
            info: RollInfo {
                schema_version: SCHEMA_VERSION,
                film: String::new(),
                process: Process::C41,
                format: "35mm".into(),
                source_camera: String::new(),
                notes: String::new(),
            },
            proxies: vec!["frames/01.tif".into(), "frames/02.tif".into()],
            exposures: vec![None, None],
        };

        let annotations = to_annotations(&roll, &[None, Some(geometry(-0.4))]);

        assert_eq!(annotations.frames.len(), 1);
        let frame = &annotations.frames[0];
        assert_eq!(frame.frame, "02");
        assert_eq!(frame.rotation_deg, -0.4);
        assert_eq!(frame.crop.x, 0.1);
        assert_eq!(frame.crop.height, 0.6);
    }
}
