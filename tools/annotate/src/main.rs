//! Developer tool that makes the reference annotations of one test roll:
//! crop, fine rotation, orientation, and mirror flag of each proxy.
//!
//! Run with `cargo run -p inverso-annotate -- testdata/rolls/<roll-id>`.
//! The result is `<roll-dir>/annotations.json`.

mod app;
mod roll;

use std::path::PathBuf;

use clap::Parser;

use crate::app::State;
use crate::roll::{Roll, load_annotations};

/// Annotates the proxies of one roll in `testdata/rolls/`.
#[derive(Parser)]
#[command(version)]
struct Args {
    /// Roll folder with `roll.json` and `frames/`.
    roll_dir: PathBuf,
}

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt::init();
    let args = Args::parse();

    let roll = Roll::load(&args.roll_dir)?;
    let annotations = load_annotations(&roll.annotations_path)?;
    iced::application(
        move || State::new(roll.clone(), annotations.clone()),
        State::update,
        State::view,
    )
    .title(State::title)
    .subscription(State::subscription)
    // The app saves first and then closes the window itself.
    .exit_on_close_request(false)
    .run()?;
    Ok(())
}
