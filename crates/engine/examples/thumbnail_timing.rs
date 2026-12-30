//! Times the thumbnails of the roll grid for a folder of color negative
//! scans, on the CPU and on the GPU, and those of a session for a folder of
//! digital photos: once as after the open of a project, and once after an
//! exposure change of all images. The roll is analyzed first, without
//! thumbnails.
//!
//! `cargo run --release -p inverso-engine --example thumbnail_timing -- <scan folder> <photo folder>`

use std::error::Error;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Instant;

use inverso_core::LinearImage;
use inverso_engine::{
    Backend, Engine, EngineError, EngineOptions, GpuMode, PRINT_ENGINE, SessionEngine,
    has_photo_extension, has_supported_extension,
};
use inverso_project::{FilmFormat, FilmType, Frame, PrintSession, Roll, SessionPhoto};

/// Long side of the grid thumbnails in the app.
const THUMBNAIL_LONG_SIDE: usize = 320;
/// Exposure change of the second render, in stops.
const EXPOSURE_CHANGE: f32 = 0.3;

fn main() -> Result<(), Box<dyn Error>> {
    let mut folders = std::env::args_os().skip(1).map(PathBuf::from);
    let (Some(scans), Some(photos)) = (folders.next(), folders.next()) else {
        return Err("usage: thumbnail_timing <scan folder> <photo folder>".into());
    };
    time_roll(&scans)?;
    time_session(&photos)
}

fn time_roll(folder: &Path) -> Result<(), Box<dyn Error>> {
    let frames = image_files(folder, has_supported_extension)?
        .into_iter()
        .zip(1..)
        .map(|(source, number)| Frame::new(number, source))
        .collect();
    let mut roll = Roll::new(FilmType::C41, FilmFormat::Mm35, frames);
    let options = EngineOptions::default();
    Engine::new(options).analyze(&mut roll, None, |_| {}, &AtomicBool::new(false))?;
    let indices: Vec<usize> = (0..roll.frames.len()).collect();
    let mut edited = roll.clone();
    for frame in &mut edited.frames {
        frame.overrides.exposure = Some(EXPOSURE_CHANGE);
    }

    for (name, mode) in [("roll, cpu", GpuMode::Off), ("roll, gpu", GpuMode::On)] {
        let (backend, notice) = Backend::select(mode);
        if let Some(notice) = notice {
            return Err(format!("{name}: {notice:?}").into());
        }
        let engine = Engine::new(options).with_backend(backend);
        for (pass, roll) in [("open", &roll), ("edit", &edited)] {
            time_render(&format!("{name}: {pass}"), |on_image| {
                engine.render_thumbnails(
                    roll,
                    &indices,
                    THUMBNAIL_LONG_SIDE,
                    |_| {},
                    &AtomicBool::new(false),
                    |_, result| on_image(result.ok()),
                )
            })?;
        }
    }
    Ok(())
}

fn time_session(folder: &Path) -> Result<(), Box<dyn Error>> {
    let photos = image_files(folder, has_photo_extension)?
        .into_iter()
        .map(SessionPhoto::new)
        .collect();
    let session = PrintSession::new(PRINT_ENGINE, photos);
    let indices: Vec<usize> = (0..session.photos.len()).collect();
    let mut edited = session.clone();
    edited.settings.print.exposure += EXPOSURE_CHANGE;

    let engine = SessionEngine::default();
    for (pass, session) in [("open", &session), ("edit", &edited)] {
        time_render(&format!("session: {pass}"), |on_image| {
            engine.render_thumbnails(
                session,
                &indices,
                THUMBNAIL_LONG_SIDE,
                |_| {},
                &AtomicBool::new(false),
                |_, result| on_image(result.ok()),
            )
        })?;
    }
    Ok(())
}

/// The files in `folder` that `is_image` accepts, sorted by name, without the
/// `._*` files that macOS adds.
fn image_files(
    folder: &Path,
    is_image: impl Fn(&Path) -> bool,
) -> Result<Vec<PathBuf>, std::io::Error> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(folder)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<_, _>>()?;
    files.retain(|path| {
        let name = path.file_name().map(OsStr::to_string_lossy);
        path.is_file() && is_image(path) && name.is_some_and(|name| !name.starts_with("._"))
    });
    files.sort();
    Ok(files)
}

/// Runs `render`, which gives each image or `None` for a failure, and prints
/// its time and the memory of its images. The input of a conversion has the
/// size of its image, so this is also the memory of the cached inputs.
fn time_render(
    name: &str,
    render: impl FnOnce(&(dyn Fn(Option<LinearImage>) + Sync)) -> Result<(), EngineError>,
) -> Result<(), EngineError> {
    let (ready, failed, bytes) = (
        AtomicUsize::new(0),
        AtomicUsize::new(0),
        AtomicUsize::new(0),
    );
    let start = Instant::now();
    render(&|image| match image {
        Some(image) => {
            ready.fetch_add(1, Ordering::Relaxed);
            bytes.fetch_add(size_of_val(image.data()), Ordering::Relaxed);
        }
        None => _ = failed.fetch_add(1, Ordering::Relaxed),
    })?;
    println!(
        "{name}: {} thumbnails in {:.3} s, {:.1} MB ({} failed)",
        ready.into_inner(),
        start.elapsed().as_secs_f64(),
        bytes.into_inner() as f64 / 1e6,
        failed.into_inner()
    );
    Ok(())
}
