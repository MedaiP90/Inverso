//! The `detect` command: run the frame detection alone, for the tuning.

use std::fs::File;
use std::io::BufWriter;
use std::path::Path;

use anyhow::Context;
use indicatif::ProgressBar;
use inverso_engine::{Engine, EngineOptions, FrameGeometry, Polarity, Progress, frame_format};

use crate::args::{DetectArgs, FilmTypeArg, FormatArg};
use crate::convert::{Outcome, input_files};

/// Runs the `detect` command: prints one line for each frame and writes
/// the JSON result on request.
pub fn run(args: &DetectArgs, bar: &ProgressBar) -> anyhow::Result<Outcome> {
    let sources = input_files(&args.inputs, None)?;
    let polarity = match args.film {
        FilmTypeArg::C41 | FilmTypeArg::Bw => Polarity::Negative,
        FilmTypeArg::E6 => Polarity::Slide,
    };
    bar.set_message("detecting");
    let show = |progress: Progress| {
        bar.set_length(progress.total as u64);
        bar.set_position(progress.done as u64);
    };
    let detection = Engine::new(EngineOptions::default()).detect_roll(
        &sources,
        polarity,
        frame_format(args.format.film_format()),
        args.debug.as_deref(),
        show,
    )?;
    bar.finish_and_clear();

    for (index, (source, geometry)) in sources.iter().zip(&detection.frames).enumerate() {
        println!("{}", frame_line(index, source, geometry.as_ref()));
    }
    if args.format == FormatArg::Auto120 {
        println!("roll format: {:?}", detection.format);
    }
    if let Some(path) = &args.json {
        let file = File::create(path)
            .with_context(|| format!("cannot create the file {}", path.display()))?;
        serde_json::to_writer_pretty(BufWriter::new(file), &detection)
            .with_context(|| format!("cannot write the file {}", path.display()))?;
        eprintln!("detection written to {}", path.display());
    }
    Ok(if detection.frames.iter().all(Option::is_some) {
        Outcome::Complete
    } else {
        Outcome::Incomplete
    })
}

/// One line of the frame table: number, file, rotation, crop `x,y,w,h`,
/// confidence, and flags.
pub(crate) fn frame_line(index: usize, source: &Path, geometry: Option<&FrameGeometry>) -> String {
    let name = source.file_name().unwrap_or(source.as_os_str()).display();
    let Some(geometry) = geometry else {
        return format!(
            "{:02} {name}: not detected (the file cannot be decoded)",
            index + 1
        );
    };
    let crop = geometry.crop;
    format!(
        "{:02} {name}: rotation {:+.2}°, crop {:.4},{:.4},{:.4},{:.4}, confidence {:.2}, flags {:?}",
        index + 1,
        geometry.angle_deg,
        crop.x,
        crop.y,
        crop.width,
        crop.height,
        geometry.confidence,
        geometry.flags,
    )
}
