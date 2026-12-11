//! Developer tool for the frame detection on the test dataset.
//!
//! - `propose`: writes the detection output as `annotations.json` for each
//!   roll without one. The user then reviews it in `tools/annotate`.
//!
//! Run from the workspace root: `cargo run --release -p inverso-metrics -- propose`.

mod dataset;
mod propose;

use std::path::PathBuf;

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
}

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt::init();
    let args = Args::parse();
    match args.command {
        Command::Propose => propose::run(&args.rolls_dir),
    }
}
