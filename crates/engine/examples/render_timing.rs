//! Times a full-resolution render of the first frame and an export of all
//! frames of an analyzed project, on the CPU and on the GPU, and gives the
//! largest difference between the two renders in 16-bit steps. Then times
//! a change of the exposure of the first frame in a viewer, at preview and
//! at full size, without and with the frame cache.
//!
//! `cargo run --release -p inverso-engine --example render_timing -- <project file> <output folder>`
//!
//! With `RUST_LOG=inverso_gpu=debug`, it also logs the time of each part of
//! a GPU frame.

use std::error::Error;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use inverso_engine::{Backend, Engine, EngineOptions, ExportJob, GpuMode, RenderSize};
use inverso_project::Roll;
use tracing_subscriber::EnvFilter;

/// Renders after the first one, which also fills the caches and the GPU buffers.
const RENDERS: usize = 3;

/// The preview size of the frame view.
const PREVIEW: RenderSize = RenderSize::LongSide(1600);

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
    let mut cpu_slider: Option<Vec<f32>> = None;
    for (name, mode) in [("cpu", GpuMode::Off), ("gpu", GpuMode::On)] {
        let (backend, notice) = Backend::select(mode);
        if let Some(notice) = notice {
            return Err(format!("{name}: {notice:?}").into());
        }
        let engine = Engine::new(EngineOptions::default()).with_backend(backend.clone());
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

        for (size_name, size) in [("preview", PREVIEW), ("full", RenderSize::Full)] {
            let (before, after, image) = time_slider(&engine, &backend, &roll, size)?;
            println!(
                "{name}: {size_name} slider change {} s without the cache, {} s with it",
                join(&before),
                join(&after)
            );
            if size == RenderSize::Full {
                match &cpu_slider {
                    None => cpu_slider = Some(image),
                    Some(cpu) => print_difference(cpu, &image),
                }
            }
        }

        let start = Instant::now();
        let report = engine.export(
            &roll,
            &frames,
            &ExportJob {
                folder: PathBuf::from(&out).join(name),
                ..ExportJob::default()
            },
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

/// Render times without and with the frame cache, and the last image.
type SliderTimes = (Vec<f64>, Vec<f64>, Vec<f32>);

/// Times renders of the first frame at `size` after an exposure change:
/// first with a new frame cache for each render (the other caches stay),
/// then with the cache of `engine`. Gives both times and the last image.
fn time_slider(
    engine: &Engine,
    backend: &Backend,
    roll: &Roll,
    size: RenderSize,
) -> Result<SliderTimes, Box<dyn Error>> {
    let mut roll = roll.clone();
    // Fills the caches of the flat field and the defects, and the frame cache.
    engine.render_with_histogram(&roll, 0, size, |_| {})?;
    let mut times = [Vec::new(), Vec::new()];
    let mut image = Vec::new();
    for (cached, times) in [false, true].into_iter().zip(&mut times) {
        for step in 1..=RENDERS {
            roll.frames[0].overrides.exposure = Some(step as f32 * 0.1);
            let start = Instant::now();
            let render = if cached {
                engine.render_with_histogram(&roll, 0, size, |_| {})?
            } else {
                // A new backend value gives the clone a new frame cache.
                let uncached = engine.clone().with_backend(backend.clone());
                uncached.render_with_histogram(&roll, 0, size, |_| {})?
            };
            times.push(start.elapsed().as_secs_f64());
            image = render.0.image.data().to_vec();
        }
    }
    let [before, after] = times;
    Ok((before, after, image))
}

fn join(times: &[f64]) -> String {
    let text: Vec<String> = times.iter().map(|time| format!("{time:.3}")).collect();
    text.join(" / ")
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
