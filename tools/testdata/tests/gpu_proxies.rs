//! The GPU renders of the real test proxies against the CPU renders,
//! without and with the defect detection. Ignored, because it reads the dataset and
//! needs a real GPU: run it on a machine with a GPU with
//! `cargo test --release -p inverso-testdata --test gpu_proxies -- --ignored --nocapture`.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use inverso_core::test_utils::ChannelDifference;
use inverso_core::{CHANNELS, DefectSettings, FilmType};
use inverso_engine::{Backend, Engine, GpuContext, RenderSize, Rendered};
use inverso_project::{FilmFormat, Frame, ManualDust, Roll};
use inverso_retouch::candidate_masks;
use inverso_testdata::{Process, RollInfo, read_json};

/// Largest and mean difference per channel of a GPU render against the CPU
/// render, on encoded output values in 0–1.
const MAX_DIFFERENCE: f32 = 1.0 / 4096.0;
const MEAN_DIFFERENCE: f32 = 1.0 / 65536.0;
/// Largest share of the pixels where the GPU and the CPU dust masks differ,
/// and largest mean difference per channel of the renders with the defect
/// detection.
const MAX_DUST_DIFFERENCE: f64 = 0.0001;
const DUST_MEAN_DIFFERENCE: f32 = 1.0 / 16384.0;
/// Largest share of the pixels where the GPU and the CPU spot candidates
/// differ.
const MAX_SPOT_DIFFERENCE: f64 = 0.001;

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
            compare_dust(&name, &cpu_engine, &gpu_engine, &roll, index);
        }
    }
}

/// The GPU render with the defect detection against the CPU render: the
/// share of the pixels where the dust masks differ, and the mean
/// difference per channel. A pixel whose mask differs can differ much (the
/// dust fill), so only the mean has a limit.
fn compare_dust(name: &str, cpu_engine: &Engine, gpu_engine: &Engine, roll: &Roll, index: usize) {
    let mut roll = roll.clone();
    roll.frames[index].overrides.defects = Some(DefectSettings::default());
    let render = |engine: &Engine| {
        engine
            .render(&roll, index, RenderSize::Full, |_| {})
            .unwrap()
    };
    let (cpu, gpu) = (render(cpu_engine), render(gpu_engine));
    assert!(gpu.gpu_notice.is_none(), "{name}: {:?}", gpu.gpu_notice);
    let (cpu_mask, gpu_mask) = (dust_mask(&cpu), dust_mask(&gpu));
    let share = mask_difference(&cpu_mask, &gpu_mask);
    let difference = ChannelDifference::between(&cpu.image, &gpu.image);
    println!(
        "{name} with dust: CPU {} px, GPU {} px, mask difference {:.4} %, mean {:?}",
        count(&cpu_mask),
        count(&gpu_mask),
        100.0 * share,
        difference.mean
    );
    assert!(
        share <= MAX_DUST_DIFFERENCE,
        "{name}: dust masks {:.4} %",
        100.0 * share
    );
    for channel in 0..CHANNELS {
        assert!(
            difference.mean[channel] <= DUST_MEAN_DIFFERENCE,
            "{name} with dust: {difference:?}"
        );
    }
}

/// The pixels of the detected dust of `rendered`, row-major.
fn dust_mask(rendered: &Rendered) -> Vec<bool> {
    let (width, height) = (rendered.image.width(), rendered.image.height());
    let mut mask = vec![false; width * height];
    let spots = rendered.dust.as_ref().expect("the detection ran");
    for rect in spots
        .detected(&ManualDust::default())
        .iter()
        .flat_map(|spot| &spot.pixels)
    {
        let (left, top) = (rect.x.max(0.0) as usize, rect.y.max(0.0) as usize);
        let right = ((rect.x + rect.width).max(0.0) as usize).min(width);
        let bottom = ((rect.y + rect.height).max(0.0) as usize).min(height);
        for y in top..bottom {
            mask[y * width + left.min(right)..y * width + right].fill(true);
        }
    }
    mask
}

/// Share of the pixels where `a` and `b` differ.
fn mask_difference(a: &[bool], b: &[bool]) -> f64 {
    let different = a.iter().zip(b).filter(|(a, b)| a != b).count();
    different as f64 / a.len() as f64
}

fn count(mask: &[bool]) -> usize {
    mask.iter().filter(|&&on| on).count()
}

/// The spot candidates of one real proxy, without the full render: a
/// regression of the GPU spot step shows here first.
#[test]
#[ignore = "needs a real GPU and reads the dataset; run in release mode"]
fn gpu_spot_candidates_of_a_proxy_match_the_cpu() {
    let gpu = GpuContext::new().expect("this test needs a usable GPU");
    let mut roll = proxy_roll(&rolls_dir().join("c41-35mm-portra160-01"));
    let engine = Engine::default();
    engine
        .analyze(&mut roll, None, |_| {}, &AtomicBool::new(false))
        .unwrap();
    let scan = engine.defect_scan(&roll, 0).unwrap();
    let masks = |filters: Option<&dyn inverso_core::DefectFilters>| {
        candidate_masks(
            &scan.image,
            &scan.film_base,
            scan.film_axis,
            scan.detector_scale(),
            filters,
        )
        .unwrap()
    };
    let (cpu, gpu) = (masks(None), masks(Some(&gpu)));
    for (index, polarity) in ["up", "down"].iter().enumerate() {
        let (cpu, gpu) = (&cpu.spots[index], &gpu.spots[index]);
        let share = mask_difference(cpu, gpu);
        println!(
            "spots {polarity}: CPU {} px, GPU {} px, difference {:.4} %",
            count(cpu),
            count(gpu),
            100.0 * share
        );
        assert!(
            share <= MAX_SPOT_DIFFERENCE,
            "spots {polarity}: {:.4} %",
            100.0 * share
        );
    }
}
