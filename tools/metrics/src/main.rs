//! Developer tool for the frame detection on the test dataset.
//!
//! - `propose`: writes the detection output as `annotations.json` for each
//!   roll without one. The user then reviews it in `tools/annotate`.
//! - `detect`: compares the detection with the reviewed annotations and
//!   fails (exit code 1) if a target of the frame detection is missed.
//!
//! Run from the workspace root: `cargo run --release -p inverso-metrics -- detect`.

mod dataset;
mod detect;
mod geometry;
mod propose;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

/// Frame detection tools for `testdata/rolls/`.
#[derive(Parser)]
#[command(version)]
struct Args {
    /// Folder with one subfolder per roll.
    #[arg(long, default_value = "testdata/rolls")]
    rolls_dir: PathBuf,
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
}

fn main() -> anyhow::Result<ExitCode> {
    tracing_subscriber::fmt::init();
    let args = Args::parse();
    match args.command {
        Command::Propose => propose::run(&args.rolls_dir).map(|()| ExitCode::SUCCESS),
        Command::Detect { report } => {
            let passed = detect::run(&args.rolls_dir, &report)?;
            Ok(if passed {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            })
        }
    }
}
