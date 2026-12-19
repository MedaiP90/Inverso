//! Times the thumbnails of the roll grid for a folder of color negative
//! scans, on the CPU and on the GPU: once as after the open of a project,
//! and once after an exposure change of all frames. The roll is analyzed
//! first, without thumbnails.
//!
//! `cargo run --release -p inverso-engine --example thumbnail_timing -- <scan folder>`

use std::error::Error;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Instant;

use inverso_engine::{Backend, Engine, EngineOptions, GpuMode};
use inverso_project::{FilmFormat, FilmType, Frame, Roll};

/// Long side of the roll grid thumbnails in the app.
const THUMBNAIL_LONG_SIDE: usize = 320;

fn main() -> Result<(), Box<dyn Error>> {
    let Some(folder) = std::env::args_os().nth(1) else {
        return Err("usage: thumbnail_timing <scan folder>".into());
    };
    let mut sources: Vec<PathBuf> = std::fs::read_dir(folder)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<_, _>>()?;
    sources.sort();
    let frames = sources
        .into_iter()
        .zip(1..)
        .map(|(source, number)| Frame::new(number, source))
        .collect();
    let mut roll = Roll::new(FilmType::C41, FilmFormat::Mm35, frames);
    let options = EngineOptions::default();
    Engine::new(options).analyze(&mut roll, None, |_| {}, &AtomicBool::new(false))?;
    let indices: Vec<usize> = (0..roll.frames.len()).collect();

    for (name, mode) in [("cpu", GpuMode::Off), ("gpu", GpuMode::On)] {
        let (backend, notice) = Backend::select(mode);
        if let Some(notice) = notice {
            return Err(format!("{name}: {notice:?}").into());
        }
        let engine = Engine::new(options).with_backend(backend);
        let mut edited = roll.clone();
        for frame in &mut edited.frames {
            frame.overrides.exposure = Some(0.3);
        }
        for (pass, roll) in [("open", &roll), ("edit", &edited)] {
            let start = Instant::now();
            let failed = AtomicUsize::new(0);
            engine.render_thumbnails(
                roll,
                &indices,
                THUMBNAIL_LONG_SIDE,
                |_| {},
                &AtomicBool::new(false),
                |_, result| _ = failed.fetch_add(usize::from(result.is_err()), Ordering::Relaxed),
            )?;
            let failed = failed.into_inner();
            println!(
                "{name}: {pass} thumbnails of {} frames {:.2} s ({failed} failed)",
                indices.len(),
                start.elapsed().as_secs_f64()
            );
        }
    }
    Ok(())
}
