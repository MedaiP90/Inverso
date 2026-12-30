//! The `convert` command: build or load the roll, analyze it, export it.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use anyhow::{Context, bail, ensure};
use indicatif::ProgressBar;
use inverso_engine::{
    Backend, Engine, EngineOptions, ExportJob, ExportPresets, ExportReport, ExportSettings,
    Progress, has_supported_extension, is_hidden,
};
use inverso_project::{
    BwOutput, BwSource, DefectSettings, FilmFormat, FilmType, Frame, FringeRemoval, Roll,
    RollMetadata,
};

use crate::args::{
    BwChannelArg, BwOutputArg, ConvertArgs, ExportArgs, FilmTypeArg, FormatArg, FrameNumbers,
};
use crate::detect::frame_line;

/// How a conversion ended without a fatal error.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// All frames are exported.
    Complete,
    /// Some frames failed or were not done because of a cancel.
    Incomplete,
}

/// Runs the `convert` command. `bar` shows the progress, `cancel` stops it
/// after the frames that are in work.
pub fn run(
    args: ConvertArgs,
    backend: Backend,
    bar: &ProgressBar,
    cancel: &AtomicBool,
) -> anyhow::Result<Outcome> {
    let film = args.film_type.map(film_type);
    if let Some(jobs) = args.jobs {
        rayon::ThreadPoolBuilder::new()
            .num_threads(jobs.get())
            .build_global()
            .context("cannot start the worker threads")?;
    }
    let mut roll = load_roll(&args, film)?;
    apply_settings(&mut roll, &args, film)?;
    if let Some(path) = &args.metadata {
        apply_metadata(&mut roll, path)?;
    }
    check_out_dir(roll.frames.iter().map(|frame| &frame.source), &args.out)?;
    let job = ExportJob {
        settings: export_settings(&args.export)?,
        folder: args.out.clone(),
        roll_name: roll_name(args.project.as_deref(), &args.inputs),
    };
    let numbers: Vec<u32> = roll.frames.iter().map(|frame| frame.number).collect();
    let indices = frame_indices(&numbers, args.export.frames.as_ref())?;

    let engine = Engine::new(EngineOptions {
        detect_frames: !args.no_detect,
        ..EngineOptions::default()
    })
    .with_backend(backend);
    // The engine logs the frames that the analysis skips; the export
    // fails on them again and lists them at the end.
    analyze_if_needed(&mut roll, &engine, bar, cancel)?;
    if args.remove_fringes {
        bar.set_message("measuring the lens");
        turn_on_fringe_removal(&mut roll, &engine, cancel)?;
    }
    if let Some(path) = &args.save_project {
        inverso_project::save(&roll, path)?;
        tracing::info!("project saved to {}", path.display());
    }

    bar.reset();
    bar.set_message("exporting");
    let report = engine.export(&roll, &indices, &job, show_progress(bar), cancel)?;
    bar.finish_and_clear();

    let outcome = print_report(&report, indices.len(), &args.out, |index| {
        source_of(&roll, index)
    });
    print_frames_to_check(&roll);
    Ok(outcome)
}

/// Shows the progress of an engine operation on `bar`.
pub fn show_progress(bar: &ProgressBar) -> impl Fn(Progress) + Sync {
    |progress| {
        bar.set_length(progress.total as u64);
        bar.set_position(progress.done as u64);
    }
}

/// Analyzes `roll` if it has no analysis yet, with the progress on `bar`.
pub fn analyze_if_needed(
    roll: &mut Roll,
    engine: &Engine,
    bar: &ProgressBar,
    cancel: &AtomicBool,
) -> anyhow::Result<()> {
    if roll.negative.is_none() {
        bar.set_message("analyzing");
        engine.analyze(roll, None, show_progress(bar), cancel)?;
    }
    Ok(())
}

/// Tells the user which of the `total` files were written, which failed, and
/// whether the GPU failed.
/// `source_of` gives the input file of an index in the report.
pub fn print_report<'a>(
    report: &ExportReport,
    total: usize,
    out: &Path,
    source_of: impl Fn(usize) -> &'a Path,
) -> Outcome {
    eprintln!(
        "{} of {total} frames written to {}",
        report.written.len(),
        out.display()
    );
    for failure in &report.failures {
        eprintln!(
            "failed: {}: {}",
            source_of(failure.index).display(),
            chain(&failure.error)
        );
    }
    if report.cancelled {
        eprintln!("cancelled: the other frames were not converted");
    }
    if let Some(notice) = &report.gpu_notice {
        eprintln!("{}", notice.text());
    }
    if report.failures.is_empty() && !report.cancelled {
        Outcome::Complete
    } else {
        Outcome::Incomplete
    }
}

/// The export settings: the preset, or the defaults, with the options of
/// the command line on top.
pub fn export_settings(args: &ExportArgs) -> anyhow::Result<ExportSettings> {
    let mut settings = match &args.preset {
        Some(name) => {
            let presets = ExportPresets::default_path()
                .map(|path| ExportPresets::load(&path))
                .unwrap_or_default();
            presets.find(name).with_context(|| {
                format!(
                    "unknown export preset \"{name}\"; known presets: {}",
                    presets.names().join(", ")
                )
            })?
        }
        None => ExportSettings::default(),
    };
    if let Some(format) = args.file_format {
        settings.format = format.format();
    }
    if let Some(bits) = args.bits {
        settings.bits = bits;
    }
    if let Some(space) = args.color_space {
        settings.color_space = space.space();
    }
    if let Some(quality) = args.quality {
        settings.quality = quality;
    }
    if let Some(template) = &args.template {
        settings.template = template.clone();
    }
    if let Some(long_side) = args.resize {
        settings.long_side = Some(long_side);
    }
    Ok(settings)
}

/// The indices of the `selected` frame numbers in `known`, or of all frames.
pub fn frame_indices(known: &[u32], selected: Option<&FrameNumbers>) -> anyhow::Result<Vec<usize>> {
    let Some(FrameNumbers(numbers)) = selected else {
        return Ok((0..known.len()).collect());
    };
    numbers
        .iter()
        .map(|&number| {
            known
                .iter()
                .position(|&known| known == number)
                .with_context(|| format!("there is no frame {number}"))
        })
        .collect()
}

/// The name of the roll for the file names: the folder of the project
/// file, or the folder of the scans.
fn roll_name(project: Option<&Path>, inputs: &[PathBuf]) -> String {
    let folder = match (project, inputs) {
        (Some(project), _) => project.parent(),
        (None, [dir]) if dir.is_dir() => Some(dir.as_path()),
        (None, inputs) => inputs.first().and_then(|file| file.parent()),
    };
    // A bare file name has an empty parent: the current folder.
    let folder = folder.map(|folder| {
        if folder.as_os_str().is_empty() {
            Path::new(".")
        } else {
            folder
        }
    });
    folder
        .and_then(|folder| folder.canonicalize().ok())
        .and_then(|folder| {
            folder
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
        })
        .unwrap_or_default()
}

/// The film type of the roll.
fn film_type(film_type: FilmTypeArg) -> FilmType {
    match film_type {
        FilmTypeArg::C41 => FilmType::C41,
        FilmTypeArg::Bw => FilmType::Bw,
        FilmTypeArg::E6 => FilmType::E6,
    }
}

/// Loads the project file, or makes a new roll of `film` from the input
/// files.
fn load_roll(args: &ConvertArgs, film: Option<FilmType>) -> anyhow::Result<Roll> {
    if let Some(path) = &args.project {
        return Ok(inverso_project::load(path)?);
    }
    let sources = input_files(
        &args.inputs,
        args.flat_field.as_deref(),
        has_supported_extension,
    )?;
    let frames = (1..)
        .zip(sources)
        .map(|(number, source)| Frame::new(number, source))
        .collect();
    // Clap requires the type when there is no project.
    Ok(Roll::new(
        film.unwrap_or_default(),
        FilmFormat::Mm35,
        frames,
    ))
}

/// Replaces the metadata of `roll` with the metadata file at `path`. The
/// scanning device stays, because it comes from the scan files.
fn apply_metadata(roll: &mut Roll, path: &Path) -> anyhow::Result<()> {
    let scanning_device = roll.metadata.scanning_device.take();
    roll.metadata = RollMetadata {
        scanning_device,
        ..inverso_project::load_metadata(path)?
    };
    Ok(())
}

/// Lists the scan files: all supported files of one folder sorted by name,
/// or the given files in their order. The flat-field photo is not a frame.
///
/// `is_supported` tells the files of the folder that the command can read.
pub fn input_files(
    inputs: &[PathBuf],
    flat_field: Option<&Path>,
    is_supported: fn(&Path) -> bool,
) -> anyhow::Result<Vec<PathBuf>> {
    let files = match inputs {
        [dir] if dir.is_dir() => {
            let mut files = Vec::new();
            for entry in fs::read_dir(dir)
                .with_context(|| format!("cannot read the folder {}", dir.display()))?
            {
                let path = entry?.path();
                if path.is_file() && !is_hidden(&path) && is_supported(&path) {
                    files.push(path);
                }
            }
            files.sort();
            let flat = flat_field.and_then(|path| path.canonicalize().ok());
            files.retain(|path| flat.is_none() || path.canonicalize().ok() != flat);
            ensure!(
                !files.is_empty(),
                "the folder {} has no supported image files",
                dir.display()
            );
            files
        }
        _ => {
            for path in inputs {
                ensure!(
                    path.is_file(),
                    "{} is not a file; give one folder or a list of files",
                    path.display()
                );
            }
            inputs.to_vec()
        }
    };
    Ok(files)
}

/// Applies the roll settings of the command line. A changed setting makes
/// the stored analysis invalid, so the roll is analyzed again.
fn apply_settings(
    roll: &mut Roll,
    args: &ConvertArgs,
    film: Option<FilmType>,
) -> anyhow::Result<()> {
    let format = args.format.map(FormatArg::film_format);
    let bw_source = args.bw_channel.map(|channel| match channel {
        BwChannelArg::Luminance => BwSource::Luminance,
        BwChannelArg::Green => BwSource::Green,
    });
    let changed = args.flat_field.is_some()
        || args.base_rect.is_some()
        || args.crop.is_some()
        || args.rotate.is_some()
        || args.no_detect
        || bw_source.is_some_and(|source| source != roll.bw_source)
        || format.is_some_and(|format| format != roll.format);
    if let Some(film) = film {
        roll.set_film(film);
    }
    if let Some(format) = format {
        roll.format = format;
    }
    if let Some(source) = bw_source {
        roll.bw_source = source;
    }
    if let Some(output) = args.bw_output {
        roll.bw_output = match output {
            BwOutputArg::Gray => BwOutput::Gray,
            BwOutputArg::Rgb => BwOutput::Rgb,
        };
    }
    if let Some(path) = &args.flat_field {
        roll.flat_field = Some(path.clone());
    }
    if let Some(rect) = args.base_rect {
        roll.film_base_rect = Some(rect);
    }
    if args.gray_world {
        // Gray world is a frame value; it does not change the analysis.
        for frame in &mut roll.frames {
            frame.overrides.gray_world = Some(true);
        }
    }
    if let Some(sensitivity) = args.defects {
        // The detection is a frame value; it does not change the analysis.
        let settings = DefectSettings::all(sensitivity.sensitivity());
        for frame in &mut roll.frames {
            frame.overrides.defects = Some(settings);
        }
    }
    if let Some(rect) = args.crop {
        roll.crop = Some(rect);
        // The manual crop must apply to all frames, not only to the
        // frames without a detected crop.
        roll.crop_offset = None;
    }
    if let Some(degrees) = args.rotate {
        roll.rotation = degrees;
    }
    if changed {
        roll.negative = None;
    }
    ensure!(
        roll.rotation == 0.0 || roll.crop.is_some(),
        "--rotate needs a crop (--crop)"
    );
    ensure!(!roll.frames.is_empty(), "the roll has no frames");
    Ok(())
}

/// Measures the color shift of the lens and turns the fringe removal of
/// `roll` on. The stored analysis stays valid.
fn turn_on_fringe_removal(
    roll: &mut Roll,
    engine: &Engine,
    cancel: &AtomicBool,
) -> anyhow::Result<()> {
    if roll.film.is_gray() {
        tracing::warn!("--remove-fringes has no effect on a B&W roll");
        return Ok(());
    }
    let shift = engine.measure_color_shift(roll, cancel)?;
    roll.fringe_removal = Some(FringeRemoval::new(shift));
    Ok(())
}

/// Lists the frames whose detected crop has a low confidence, with the
/// reasons. A manual crop replaces the detected crops, so then there is
/// nothing to check.
fn print_frames_to_check(roll: &Roll) {
    if roll.crop.is_some() {
        return;
    }
    for (index, frame) in roll.frames.iter().enumerate() {
        if let Some(geometry) = &frame.geometry
            && geometry.needs_check()
        {
            eprintln!(
                "check: {}",
                frame_line(index, &frame.source, Some(geometry))
            );
        }
    }
}

/// Refuses an output folder that holds input files, so the export can
/// never mix its files with them.
pub fn check_out_dir<'a>(
    sources: impl IntoIterator<Item = &'a PathBuf>,
    out: &Path,
) -> anyhow::Result<()> {
    let Ok(out) = out.canonicalize() else {
        return Ok(()); // It does not exist yet, so it holds no input file.
    };
    for source in sources {
        let folder = source.parent().map(|dir| {
            if dir.as_os_str().is_empty() {
                Path::new(".")
            } else {
                dir
            }
        });
        if folder.and_then(|dir| dir.canonicalize().ok()).as_ref() == Some(&out) {
            bail!(
                "the output folder {} holds input scans or photos; choose another folder",
                out.display()
            );
        }
    }
    Ok(())
}

fn source_of(roll: &Roll, index: usize) -> &Path {
    &roll.frames[index].source
}

/// The error and its causes on one line.
fn chain(error: &dyn std::error::Error) -> String {
    std::iter::successors(Some(error), |error| error.source())
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(": ")
}
