//! Times the film simulation on the GPU for photos of any size, without a photo
//! file: `cargo run --release -p inverso-engine --example chain_timing -- 24 45 100`
//! (megapixels).
//!
//! It also prints a hash of each picture, to compare two versions of the code.
//! `RUST_LOG=inverso=debug` logs the parts of the work on the GPU.

use std::error::Error;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use inverso_core::color::SRGB_TO_XYZ;
use inverso_core::{CameraImage, LinearImage, PrintSettings};
use inverso_engine::{Backend, GpuMode};
use inverso_print::{PrintOutput, Printer};
use tracing_subscriber::EnvFilter;

const RUNS: usize = 3;

fn main() -> Result<(), Box<dyn Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env())
        .init();
    let (backend, notice) = Backend::select(GpuMode::On);
    let Some(gpu) = backend.gpu() else {
        return Err(notice.map_or("no GPU".into(), |notice| notice.text().into()));
    };
    let printer = Printer::new(&PrintSettings::default(), &PrintOutput::default())?;
    for megapixels in std::env::args().skip(1) {
        let photo = photo(megapixels.parse()?)?;
        for _ in 0..RUNS {
            let photo = photo.clone();
            let start = Instant::now();
            let (print, error) = printer.print_on(gpu, photo, 0.0, &AtomicBool::new(false))?;
            let seconds = start.elapsed().as_secs_f32();
            if let Some(error) = error {
                println!("{megapixels} MP: printed on the CPU in {seconds:.2} s: {error}");
                break;
            }
            let mut hasher = DefaultHasher::new();
            for value in print.data() {
                value.to_bits().hash(&mut hasher);
            }
            println!(
                "{megapixels} MP: {seconds:.2} s, hash {:016x}",
                hasher.finish()
            );
        }
    }
    Ok(())
}

/// A 3:2 photo with smooth colors, hard edges, and small lights.
fn photo(megapixels: f32) -> Result<CameraImage, Box<dyn Error>> {
    let height = (megapixels * 1e6 / 1.5).sqrt() as usize;
    let width = height * 3 / 2;
    let mut data = Vec::with_capacity(width * height * 3);
    for y in 0..height {
        for x in 0..width {
            let light = if x % 97 < 3 && y % 61 < 3 { 5.0 } else { 0.0 };
            let edge = if (x / 200 + y / 200) % 2 == 0 {
                1.0
            } else {
                0.2
            };
            let (across, down) = (x as f32 / width as f32, y as f32 / height as f32);
            data.extend([across, down, 1.0 - across].map(|value| 0.5 * value * edge + light));
        }
    }
    Ok(CameraImage {
        image: LinearImage::try_new(width, height, data)?,
        camera_to_xyz: SRGB_TO_XYZ,
    })
}
