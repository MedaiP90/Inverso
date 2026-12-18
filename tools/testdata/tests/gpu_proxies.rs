//! The GPU renders of the real test proxies against the CPU renders,
//! without the defect detection. Ignored, because it reads the dataset and
//! needs a real GPU: run it on a machine with a GPU with
//! `cargo test --release -p inverso-testdata --test gpu_proxies -- --ignored --nocapture`.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use inverso_core::test_utils::ChannelDifference;
use inverso_core::{CHANNELS, FilmType};
use inverso_engine::{Backend, Engine, GpuContext, RenderSize};
use inverso_project::{FilmFormat, Frame, Roll};
use inverso_testdata::{Process, RollInfo, read_json};

/// Largest and mean difference per channel of a GPU render against the CPU
/// render, on encoded output values in 0–1.
const MAX_DIFFERENCE: f32 = 1.0 / 4096.0;
const MEAN_DIFFERENCE: f32 = 1.0 / 65536.0;

fn rolls_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/rolls")
}

/// A roll of the proxies in `dir`, with the film type of its `roll.json`.
fn proxy_roll(dir: &Path) -> Roll {
    let info: RollInfo = read_json(&dir.join("roll.json")).unwrap();
    assert_eq!(info.format, "35mm", "{}: only 35mm rolls", dir.display());
    let film = match info.process {
        Process::C41 => FilmType::C41,
        Process::BlackAndWhite => FilmType::Bw,
        Process::E6 => FilmType::E6,
    };
    let mut tifs: Vec<PathBuf> = std::fs::read_dir(dir.join("frames"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "tif"))
        .collect();
    tifs.sort();
    let frames = tifs
        .into_iter()
        .zip(1..)
        .map(|(tif, number)| Frame::new(number, tif))
        .collect();
    Roll::new(film, FilmFormat::Mm35, frames)
}

#[test]
#[ignore = "needs a real GPU and reads the dataset; run in release mode"]
fn gpu_renders_of_the_proxies_match_the_cpu() {
    let gpu = GpuContext::new().expect("this test needs a usable GPU");
    println!("GPU: {}", gpu.info().name);
    let cpu_engine = Engine::default();
    let gpu_engine = Engine::default().with_backend(Backend::Gpu(gpu));
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(rolls_dir())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    dirs.sort();
    for dir in dirs {
        let mut roll = proxy_roll(&dir);
        cpu_engine
            .analyze(&mut roll, None, |_| {}, &AtomicBool::new(false))
            .unwrap();
        let roll_name = dir.file_name().unwrap().to_string_lossy().into_owned();
        for index in 0..roll.frames.len() {
            let render = |engine: &Engine| {
                engine
                    .render(&roll, index, RenderSize::Full, |_| {})
                    .unwrap()
            };
            let (cpu, gpu) = (render(&cpu_engine), render(&gpu_engine));
            let name = format!("{roll_name} frame {index}");
            assert!(gpu.gpu_notice.is_none(), "{name}: {:?}", gpu.gpu_notice);
            let difference = ChannelDifference::between(&cpu.image, &gpu.image);
            println!("{name}: {difference:?}");
            for channel in 0..CHANNELS {
                assert!(
                    difference.max[channel] <= MAX_DIFFERENCE
                        && difference.mean[channel] <= MEAN_DIFFERENCE,
                    "{name}: {difference:?}"
                );
            }
        }
    }
}
