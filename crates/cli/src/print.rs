//! The `print` command: print digital photos on a simulated film and paper.

use std::fmt::Write as _;
use std::io::{self, Write as _};
use std::sync::atomic::AtomicBool;

use anyhow::{Context, bail};
use indicatif::ProgressBar;
use inverso_engine::{
    ExportJob, Film, OutputPath, PrintJob, PrintSettings, Progress, export_prints, films,
    has_photo_extension, papers,
};

use crate::args::PrintArgs;
use crate::convert::{
    Outcome, check_out_dir, export_settings, frame_indices, input_files, print_report, roll_name,
};

/// Runs the `print` command. `bar` shows the progress, `cancel` stops it
/// after the photo that is in work.
pub fn run(args: PrintArgs, bar: &ProgressBar, cancel: &AtomicBool) -> anyhow::Result<Outcome> {
    if args.list_films {
        io::stdout()
            .write_all(film_list().as_bytes())
            .context("cannot write the film list")?;
        return Ok(Outcome::Complete);
    }
    // Clap requires both values when there is no `--list-films`.
    let (Some(film), Some(out)) = (args.film, args.out) else {
        bail!("--film and --out are necessary");
    };
    let is_scan = Film::by_id(&film)?.output_path() == OutputPath::DirectScan;
    if is_scan && args.paper.is_some() {
        bail!("the film {film} is already a positive and has no print; remove --paper");
    }
    let settings = PrintSettings {
        film,
        paper: args.paper,
        exposure: args.exposure,
        temperature: args.temperature,
        tint: args.tint,
        print_exposure: args.print_exposure,
        filter_magenta: args.filter_magenta,
        filter_yellow: args.filter_yellow,
        grain: args.grain,
        halation: args.halation,
    };
    let photos = input_files(&args.inputs, None, has_photo_extension)?;
    check_out_dir(&photos, &out)?;
    let numbers: Vec<u32> = (1..).take(photos.len()).collect();
    let selected = frame_indices(&numbers, args.export.frames.as_ref())?;
    let job = PrintJob {
        photos,
        selected,
        settings,
        film_format: args.film_format.film_format(),
        export: ExportJob {
            settings: export_settings(&args.export)?,
            roll_name: roll_name(None, &args.inputs),
            folder: out,
        },
    };

    let total = job.selected.len();
    bar.set_message("printing");
    bar.set_length(total as u64);
    let show = |progress: Progress| bar.set_position(progress.done as u64);
    let report = export_prints(&job, show, cancel)?;
    bar.finish_and_clear();
    Ok(print_report(&report, total, &job.export.folder, |index| {
        &job.photos[index]
    }))
}

/// Each film, and below it each paper with its label for this film.
fn film_list() -> String {
    let mut list = String::new();
    for film in films() {
        let path = match film.output_path() {
            OutputPath::Print { .. } => "print",
            OutputPath::DirectScan => "scan of the film, no paper",
        };
        // Writing to a String cannot fail.
        let _ = writeln!(list, "{:<34} {}: {path}", film.id(), film.name());
        for paper in papers() {
            if let Some(label) = film.paper_label(paper) {
                let _ = writeln!(list, "  {:<32} {}: {label}", paper.id(), paper.name());
            }
        }
    }
    list
}
