//! Command-line interface for batch conversion of film rolls without a GUI,
//! for the frame and defect detection alone, and for prints of digital photos.
//!
//! Exit codes: 0 = all frames converted (or detected), 1 = some frames failed or were
//! cancelled, 2 = invalid arguments or a fatal error.

mod args;
mod convert;
mod defects;
mod detect;
mod print;

use std::io::{self, Write};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};

use clap::Parser;
use indicatif::{ProgressBar, ProgressStyle};
use tracing_subscriber::EnvFilter;

use inverso_engine::Backend;

use crate::args::{Cli, Command, GpuArg};
use crate::convert::Outcome;

/// Set by Ctrl-C. The engine starts no new frame after it is set.
static CANCEL: AtomicBool = AtomicBool::new(false);

/// Exit code of a second Ctrl-C, which stops at once (128 + SIGINT).
const FORCED_EXIT: i32 = 130;

fn main() -> ExitCode {
    // clap prints the help or the usage error itself and exits with 0 or 2.
    let cli = Cli::parse();
    // indicatif draws nothing when stderr is not a terminal.
    let bar = ProgressBar::new(0).with_style(
        ProgressStyle::with_template("{msg:>10} [{bar:40}] {pos}/{len} frames ({elapsed})")
            .expect("the template is a valid constant")
            .progress_chars("=> "),
    );
    init_logs(&cli, &bar);
    if let Err(error) = ctrlc::set_handler(on_ctrl_c) {
        tracing::warn!("Ctrl-C cannot stop the conversion cleanly: {error}");
    }

    let result = match cli.command {
        Command::Convert(args) => convert::run(*args, gpu_backend(cli.gpu), &bar, &CANCEL),
        // Frame detection runs on the CPU only, so it opens no GPU.
        Command::Detect(args) => detect::run(&args, &bar),
        // The film simulation runs on the CPU only, so it opens no GPU.
        Command::Print(args) => print::run(*args, &bar, &CANCEL),
        Command::Defects(args) => defects::run(&args, gpu_backend(cli.gpu), &bar, &CANCEL),
    };
    bar.finish_and_clear();
    match result {
        Ok(Outcome::Complete) => ExitCode::SUCCESS,
        Ok(Outcome::Incomplete) => ExitCode::from(1),
        Err(error) => {
            eprintln!("error: {error:#}");
            ExitCode::from(2)
        }
    }
}

/// The backend for the `--gpu` setting. The selection logs its message
/// itself, so the message is not used here.
fn gpu_backend(gpu: GpuArg) -> Backend {
    Backend::select(gpu.mode()).0
}

/// The first Ctrl-C lets the frames in work finish; the second one quits.
fn on_ctrl_c() {
    if CANCEL.swap(true, Ordering::SeqCst) {
        std::process::exit(FORCED_EXIT);
    }
    eprintln!("stopping after the current frames; press Ctrl-C again to quit now");
}

/// Sends the logs to stderr with the level of `-v`/`-q`, or of `RUST_LOG`
/// when it is set. The level applies to the Inverso crates; the libraries
/// show only warnings, because their info messages are noise here. The log
/// lines do not break the progress bar.
fn init_logs(cli: &Cli, bar: &ProgressBar) {
    let level = match (cli.verbose, cli.quiet) {
        (0, 0) => "info",
        (1, _) => "debug",
        (_, 0) => "trace",
        (_, 1) => "warn",
        _ => "error",
    };
    let libraries = if level == "error" { "error" } else { "warn" };
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new(format!("{libraries},inverso={level}")));
    let bar = bar.clone();
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(move || BarWriter(bar.clone()))
        .init();
}

/// Writes to stderr while the progress bar is hidden for a moment.
struct BarWriter(ProgressBar);

impl Write for BarWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.suspend(|| io::stderr().write(buf))
    }

    fn flush(&mut self) -> io::Result<()> {
        io::stderr().flush()
    }
}
