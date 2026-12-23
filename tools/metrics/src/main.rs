//! Developer tool for the frame detection on the test dataset.
//!
//! - `propose`: writes the detection output as `annotations.json` for each
//!   roll without one. The user then reviews it in `tools/annotate`.
//! - `detect`: compares the detection with the reviewed annotations and
//!   fails (exit code 1) if a target of the frame detection is missed.
//! - `defects`: measures the defect detection on synthetic defects painted
//!   on clean local tiles, and fails if a target is missed.
//! - `patterns`: measures the rule for repeated spots on synthetic frames,
//!   with and without the rule. It needs no scan.
//!
//! Run from the workspace root: `cargo run --release -p inverso-metrics -- detect`.

mod dataset;
mod defects;
mod detect;
mod geometry;
mod patterns;
mod propose;
mod synthetic;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand, ValueEnum};
use inverso_core::Sensitivity;

/// Frame detection tools for `testdata/rolls/`.
#[derive(Parser)]
#[command(version)]
struct Args {
    /// Folder with one subfolder per roll. Repeat it for more folders. The
    /// default adds the local rolls, which are not in the repository.
    #[arg(long = "rolls-dir", default_values = ["testdata/rolls", "testdata/local/rolls"])]
    rolls_dirs: Vec<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Writes the detected crop and rotation as `annotations.json` for each
    /// roll without one. Existing files do not change.
    Propose,
    /// Measures the detection against `annotations.json`, prints a table per
    /// roll and a summary, and writes a JSON report. Exit code 1 if a target
    /// fails.
    Detect {
        /// Path of the JSON report.
        #[arg(long, default_value = "target/metrics/detect.json")]
        report: PathBuf,
    },
    /// Measures the defect detection on synthetic defects painted on the
    /// clean tiles of the tile list, prints a table per film type, and
    /// exits with code 1 if a target fails.
    Defects {
        /// The tile list: projects, frames and squares of clean areas.
        #[arg(long, default_value = "testdata/local/defects/tiles.json")]
        tiles: PathBuf,
        /// Painted variants of each tile.
        #[arg(long, default_value_t = 4)]
        seeds: u64,
        /// Sensitivity of all defect classes.
        #[arg(long, value_enum, default_value_t = SensitivityArg::Medium)]
        sensitivity: SensitivityArg,
        /// Scales the frames down to this many pixels per mm on the film,
        /// to measure a larger format. A 6x6 frame on a 24 MP scan has 71.4.
        #[arg(long)]
        px_per_mm: Option<f32>,
        /// Folder for the detector debug images of each tile, clean and
        /// with the first painted variant (about 15 MB per tile).
        #[arg(long)]
        debug: Option<PathBuf>,
    },
    /// Measures the rule for repeated spots on synthetic frames with dots, a
    /// mesh or dense dust: the accepted pattern spots and the dust recall,
    /// without and with the rule.
    Patterns {
        /// Random frames of each case.
        #[arg(long, default_value_t = 8)]
        seeds: u64,
        /// Sensitivity of all defect classes.
        #[arg(long, value_enum, default_value_t = SensitivityArg::Medium)]
        sensitivity: SensitivityArg,
    },
}

/// Sensitivity of the defect detection.
#[derive(Copy, Clone, Debug, ValueEnum)]
enum SensitivityArg {
    Low,
    Medium,
    High,
}

impl From<SensitivityArg> for Sensitivity {
    fn from(value: SensitivityArg) -> Self {
        match value {
            SensitivityArg::Low => Self::Low,
            SensitivityArg::Medium => Self::Medium,
            SensitivityArg::High => Self::High,
        }
    }
}

fn main() -> anyhow::Result<ExitCode> {
    tracing_subscriber::fmt::init();
    let args = Args::parse();
    match args.command {
        Command::Propose => propose::run(&args.rolls_dirs).map(|()| ExitCode::SUCCESS),
        Command::Detect { report } => Ok(exit_code(detect::run(&args.rolls_dirs, &report)?)),
        Command::Defects {
            tiles,
            seeds,
            sensitivity,
            px_per_mm,
            debug,
        } => Ok(exit_code(defects::run(
            &tiles,
            seeds,
            sensitivity.into(),
            px_per_mm,
            debug.as_deref(),
        )?)),
        Command::Patterns { seeds, sensitivity } => {
            patterns::run(seeds, sensitivity.into())?;
            Ok(ExitCode::SUCCESS)
        }
    }
}

fn exit_code(passed: bool) -> ExitCode {
    if passed {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
