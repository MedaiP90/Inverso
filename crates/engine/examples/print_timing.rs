//! Times each step of the export of a digital photo with all effects, on the CPU
//! and on the GPU. A larger photo is cut to 24 megapixels first.
//!
//! `RUST_LOG=inverso=debug cargo run --release -p inverso-engine --example
//! print_timing -- <photo>` also logs the steps of the film simulation.
//!
//! `cpu` or `gpu` after the photo runs only that part, for example to measure the
//! peak memory of a print on the CPU.

use std::error::Error;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use inverso_core::{CameraImage, NormRect, PrintSettings, crop_rotate, orient};
use inverso_engine::{Backend, GpuMode};
use inverso_io::{ExportFormat, ExportOptions, WhiteBalance};
use inverso_print::{PrintOutput, Printer, auto_exposure, simulation_text};
use tracing_subscriber::EnvFilter;

const RUNS: usize = 3;
const PIXELS: f32 = 24e6;

fn main() -> Result<(), Box<dyn Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env())
        .init();
    let Some(path) = std::env::args_os().nth(1) else {
        return Err("usage: print_timing <photo> [cpu|gpu]".into());
    };
    let parts: &[(&str, GpuMode)] = match std::env::args().nth(2).as_deref() {
        None => &[("GPU", GpuMode::On), ("CPU", GpuMode::Off)],
        Some("cpu") => &[("CPU", GpuMode::Off)],
        Some("gpu") => &[("GPU", GpuMode::On)],
        Some(part) => return Err(format!("unknown part: {part}").into()),
    };
    for &(name, mode) in parts {
        let (backend, notice) = Backend::select(mode);
        if let Some(notice) = notice {
            return Err(notice.text().into());
        }
        for run in 1..=RUNS {
            println!("{name}, run {run}:");
            time_export(Path::new(&path), &backend)?;
        }
    }
    Ok(())
}

/// The steps of an export in the order of the engine.
fn time_export(path: &Path, backend: &Backend) -> Result<(), Box<dyn Error>> {
    let settings = PrintSettings::default();
    let mut total = 0.0;
    let mut start = Instant::now();
    let mut lap = |name: &str| {
        let seconds = start.elapsed().as_secs_f32();
        total += seconds;
        println!("  {name}: {seconds:.2} s");
        start = Instant::now();
    };

    let frame = inverso_io::decode_photo(path, WhiteBalance::AsShot)?;
    let (mirror, quarter_turns) = (frame.orientation.mirror, frame.orientation.quarter_turns);
    let CameraImage {
        image,
        camera_to_xyz,
    } = frame.camera_image;
    let image = orient(image, mirror, quarter_turns);
    lap("decode");
    let photo = CameraImage {
        image: cut_to_size(image),
        camera_to_xyz,
    };
    let (width, height) = (photo.image.width(), photo.image.height());
    lap("cut");
    let exposure = auto_exposure(&photo)?;
    let printer = Printer::new(&settings, &PrintOutput::default())?;
    lap("auto exposure and printer setup");
    let print = match backend.gpu() {
        Some(gpu) => {
            let (print, error) = printer.print_on(gpu, photo, exposure, &AtomicBool::new(false))?;
            if let Some(error) = error {
                return Err(error.into());
            }
            print
        }
        None => printer.print(photo, exposure)?,
    };
    lap("input matrix, film simulation, and output curve");
    let metadata =
        inverso_io::read_photo_info(path)?.print_metadata(&simulation_text(&settings)?)?;
    lap("metadata");
    let options = ExportOptions {
        format: ExportFormat::Jpeg { quality: 95 },
        ..ExportOptions::default()
    };
    let file = std::env::temp_dir().join("inverso-print-timing.jpg");
    inverso_io::export(&print, &options, Some(&metadata), &file, &[path])?;
    lap("JPEG encoding and file");
    std::fs::remove_file(file)?;
    println!("  total: {total:.2} s for {width} × {height} pixels");
    Ok(())
}

fn cut_to_size(image: inverso_core::LinearImage) -> inverso_core::LinearImage {
    let part = (PIXELS / (image.width() * image.height()) as f32).sqrt();
    if part >= 1.0 {
        return image;
    }
    let rect = NormRect {
        x: 0.0,
        y: 0.0,
        width: part,
        height: part,
    };
    crop_rotate(&image, rect, 0.0)
}
