//! The `defects` command: run the defect detection alone and write its
//! debug images, for the tuning.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use indicatif::ProgressBar;
use inverso_engine::{Backend, DefectClass, DefectMap, Engine, EngineOptions, Progress};
use inverso_project::DefectSettings;

use crate::args::DefectsArgs;
use crate::convert::Outcome;

/// Runs the `defects` command: detects the defects of each frame of the
/// project with all classes on, writes the debug images of each frame to
/// a subfolder named after its scan, and prints one line for each frame.
/// `cancel` stops it before the next frame.
pub fn run(
    args: &DefectsArgs,
    backend: Backend,
    bar: &ProgressBar,
    cancel: &AtomicBool,
) -> anyhow::Result<Outcome> {
    let mut roll = inverso_project::load(&args.project)?;
    let engine = Engine::new(EngineOptions::default()).with_backend(backend);
    let show = |progress: Progress| {
        bar.set_length(progress.total as u64);
        bar.set_position(progress.done as u64);
    };
    if roll.negative.is_none() {
        bar.set_message("analyzing");
        engine.analyze(&mut roll, None, show, cancel)?;
    }
    let settings = DefectSettings::all(args.sensitivity.sensitivity());
    let total = roll.frames.len();
    bar.reset();
    bar.set_message("detecting");
    bar.set_length(total as u64);
    let mut complete = true;
    for (index, frame) in roll.frames.iter().enumerate() {
        if cancel.load(Ordering::SeqCst) {
            eprintln!("cancelled: the other frames were not detected");
            complete = false;
            break;
        }
        let name = frame.source.file_name().unwrap_or(frame.source.as_os_str());
        let stem = frame.source.file_stem().unwrap_or(name);
        let folder = args.debug.join(stem);
        let line = match engine.write_defect_debug_images(&roll, index, &settings, &folder) {
            Ok(map) => format!("{}, images in {}", summary(&map), folder.display()),
            Err(error) => {
                complete = false;
                format!("failed: {error:#}")
            }
        };
        bar.suspend(|| println!("{:02} {}: {line}", index + 1, Path::new(name).display()));
        bar.set_position(index as u64 + 1);
    }
    Ok(if complete {
        Outcome::Complete
    } else {
        Outcome::Incomplete
    })
}

/// The number of regions of each class and the flags of a frame.
fn summary(map: &DefectMap) -> String {
    let count = |wanted: fn(&DefectClass) -> bool| {
        map.regions
            .iter()
            .filter(|region| wanted(&region.class))
            .count()
    };
    format!(
        "dust {}, hairs {}, scratches {}, flags {:?}",
        count(|class| *class == DefectClass::Dust),
        count(|class| *class == DefectClass::Hair),
        count(|class| matches!(class, DefectClass::Scratch(_))),
        map.flags,
    )
}
