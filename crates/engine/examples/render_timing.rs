//! Times a full-resolution render of the first frame and an export of all
//! frames of an analyzed project, on the CPU and on the GPU, and gives the
//! largest difference between the two renders in 16-bit steps.
//!
//! `cargo run --release -p inverso-engine --example render_timing -- <project file> <output folder>`
//!
//! With `RUST_LOG=inverso_gpu=debug`, it also logs the time of each part of
//! a GPU frame.

use std::error::Error;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use inverso_engine::{Backend, Engine, EngineOptions, GpuMode, RenderSize};
use tracing_subscriber::EnvFilter;

/// Renders after the first one, which also fills the caches and the GPU buffers.
const RENDERS: usize = 3;

fn main() -> Result<(), Box<dyn Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env())
        .init();
    let mut args = std::env::args_os().skip(1);
    let (Some(project), Some(out)) = (args.next(), args.next()) else {
        return Err("usage: render_timing <project file> <output folder>".into());
    };
    let roll = inverso_project::load(project.as_ref())?;
    let frames: Vec<usize> = (0..roll.frames.len()).collect();
    let mut cpu_image: Option<Vec<f32>> = None;
    for (name, mode) in [("cpu", GpuMode::Off), ("gpu", GpuMode::On)] {
        let (backend, notice) = Backend::select(mode);
        if let Some(notice) = notice {
            return Err(format!("{name}: {notice:?}").into());
        }
        let engine = Engine::new(EngineOptions::default()).with_backend(backend);
        let mut renders = Vec::new();
        let mut image = Vec::new();
        for _ in 0..=RENDERS {
            let start = Instant::now();
            image = engine
                .render(&roll, 0, RenderSize::Full, |_| {})?
                .image
                .data()
                .to_vec();
            renders.push(start.elapsed().as_secs_f64());
        }
        let text: Vec<String> = renders.iter().map(|time| format!("{time:.2}")).collect();
        println!("{name}: full render {} s", text.join(" / "));
        match &cpu_image {
            None => cpu_image = Some(image),
            Some(cpu) => print_difference(cpu, &image),
        }

        let start = Instant::now();
        let report = engine.export(
            &roll,
            &frames,
            &PathBuf::from(&out).join(name),
            |_| {},
            &AtomicBool::new(false),
        )?;
        let notice = report.gpu_notice.map(|notice| format!(" ({notice:?})"));
        println!(
            "{name}: export of {} frames {:.2} s{}",
            report.written.len(),
            start.elapsed().as_secs_f64(),
            notice.unwrap_or_default()
        );
    }
    Ok(())
}

/// Prints the largest difference between two renders in 16-bit steps, and
/// how many values differ by more than `TOLERANCE` steps.
fn print_difference(cpu: &[f32], gpu: &[f32]) {
    const TOLERANCE: f32 = 12.0;
    if cpu.len() != gpu.len() {
        println!("difference: the renders have different sizes");
        return;
    }
    let steps: Vec<f32> = cpu
        .iter()
        .zip(gpu)
        .map(|(a, b)| (a - b).abs() * f32::from(u16::MAX))
        .collect();
    let largest = steps.iter().copied().fold(0.0, f32::max);
    let above = steps.iter().filter(|&&step| step > TOLERANCE).count();
    println!(
        "difference: largest {largest:.1} / 65535, {above} of {} values above {TOLERANCE}",
        steps.len()
    );
}
