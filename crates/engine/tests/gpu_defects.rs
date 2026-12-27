//! The defect detection filters on the GPU against the CPU reference, on a
//! synthetic frame with dust, a hair and a scratch. Without a usable GPU
//! the test skips itself (it passes), so the CI needs no GPU.

use inverso_core::{CHANNELS, DefectSettings, FilmBase, FilmType, LinearImage};
use inverso_gpu::test_utils::usable_gpu;
use inverso_retouch::{
    CandidateMasks, DetectInput, DustMask, FilmAxis, PixelScale, candidate_masks, detect_defects,
    detect_defects_with,
};

/// Largest share of the pixels where the GPU and the CPU masks differ.
const MAX_MASK_DIFFERENCE: f64 = 0.001;
const WIDTH: usize = 1600;
const HEIGHT: usize = 1200;

/// The frame is a tile of a 24 MP scan: the parameters keep their pixel sizes.
fn scan_scale() -> PixelScale {
    PixelScale::from_scan_size(6000, 4000)
}

/// Small seeded random generator (SplitMix64), so the frame repeats.
struct Random(u64);

impl Random {
    fn uniform(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) >> 40) as f32 / (1u64 << 24) as f32
    }

    fn gaussian(&mut self) -> f32 {
        let u = self.uniform().max(f32::MIN_POSITIVE);
        let v = self.uniform();
        (-2.0 * u.ln()).sqrt() * (std::f32::consts::TAU * v).cos()
    }
}

/// Density change of the defects at pixel (x, y): dust specks of both
/// polarities, a curved hair, and a thin emulsion scratch along the rows.
fn defects(x: usize, y: usize) -> f32 {
    let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
    for index in 0..24 {
        let center = (
            120.0 + 230.0 * (index % 6) as f32,
            110.0 + 190.0 * (index / 6) as f32,
        );
        let radius = 1.5 + (index % 7) as f32;
        let (dx, dy) = (px - center.0, py - center.1);
        if dx * dx + dy * dy <= radius * radius {
            return if index % 5 == 4 { -0.25 } else { 0.3 };
        }
    }
    let (dx, dy) = (px - 300.0, py - 1300.0);
    if ((dx * dx + dy * dy).sqrt() - 700.0).abs() <= 1.5 && dy < 0.0 && dx > 0.0 {
        return 0.25;
    }
    if (1000.0..1001.5).contains(&py) && (200.0..1400.0).contains(&px) {
        return -0.12;
    }
    0.0
}

/// A negative of a smooth scene with film grain and the defects.
fn synthetic_frame(base: &FilmBase) -> LinearImage {
    let mut random = Random(97);
    let base = base.channels();
    let mut data = Vec::with_capacity(WIDTH * HEIGHT * CHANNELS);
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let scene = 0.5
                + 0.3 * ((x as f32 / 310.0).sin() * (y as f32 / 230.0).cos()).abs()
                + defects(x, y);
            for (channel, base) in base.iter().enumerate() {
                let density = scene + 0.08 * channel as f32 + 0.012 * random.gaussian();
                data.push(base * 10f32.powf(-density));
            }
        }
    }
    LinearImage::try_new(WIDTH, HEIGHT, data).expect("the frame has its size")
}

/// Share of the pixels where `a` and `b` differ.
fn difference(a: &[bool], b: &[bool]) -> f64 {
    let different = a.iter().zip(b).filter(|(a, b)| a != b).count();
    different as f64 / a.len() as f64
}

fn count(mask: &[bool]) -> usize {
    mask.iter().filter(|&&on| on).count()
}

fn compare(name: &str, cpu: &[bool], gpu: &[bool]) {
    let share = difference(cpu, gpu);
    println!(
        "{name}: CPU {} px, GPU {} px, difference {:.4} %",
        count(cpu),
        count(gpu),
        100.0 * share
    );
    assert!(
        share < MAX_MASK_DIFFERENCE,
        "{name}: the masks differ in {:.4} % of the pixels",
        100.0 * share
    );
}

fn compare_masks(axis: FilmAxis, cpu: &CandidateMasks, gpu: &CandidateMasks) {
    for (index, polarity) in ["up", "down"].iter().enumerate() {
        compare(
            &format!("{axis:?} spots {polarity}"),
            &cpu.spots[index],
            &gpu.spots[index],
        );
        compare(
            &format!("{axis:?} lines {polarity}"),
            &cpu.lines[index],
            &gpu.lines[index],
        );
    }
}

#[test]
fn gpu_candidate_masks_match_the_cpu() {
    let Some(gpu) = usable_gpu() else {
        return;
    };
    let base = FilmBase::try_new([0.8, 0.5, 0.3]).expect("a valid film base");
    let image = synthetic_frame(&base);
    for axis in [FilmAxis::Horizontal, FilmAxis::Vertical] {
        let cpu_masks =
            candidate_masks(&image, &base, axis, scan_scale(), None).expect("the CPU never fails");
        let gpu_masks = candidate_masks(&image, &base, axis, scan_scale(), Some(&gpu))
            .expect("the GPU filters run");
        assert!(count(&cpu_masks.spots[0]) > 0, "the CPU finds the dust");
        assert!(count(&cpu_masks.lines[0]) > 0, "the CPU finds the hair");
        compare_masks(axis, &cpu_masks, &gpu_masks);
    }
}

/// The final dust mask (the pixels that the fill repairs) of every film
/// type is the same on the GPU and on the CPU, but for a few pixels on the
/// border of the regions.
#[test]
fn gpu_dust_masks_match_the_cpu_for_every_film_type() {
    let Some(gpu) = usable_gpu() else {
        return;
    };
    let base = FilmBase::try_new([0.8, 0.5, 0.3]).expect("a valid film base");
    let image = synthetic_frame(&base);
    let settings = DefectSettings::default();
    for film in [FilmType::C41, FilmType::Bw, FilmType::E6] {
        let input = DetectInput {
            image: &image,
            film_base: &base,
            film_type: film,
            film_axis: FilmAxis::Horizontal,
            scale: scan_scale(),
            settings: &settings,
        };
        let cpu = detect_defects(&input);
        let gpu = detect_defects_with(&input, &gpu).expect("the GPU filters run");
        println!(
            "{film:?} regions: CPU {}, GPU {}",
            cpu.regions.len(),
            gpu.regions.len()
        );
        let cpu_mask = pixels(&cpu.dust_mask());
        assert!(count(&cpu_mask) > 0, "{film:?}: the CPU finds defects");
        compare(
            &format!("{film:?} dust mask"),
            &cpu_mask,
            &pixels(&gpu.dust_mask()),
        );
    }
}

/// The pixels of the runs of `mask`, one flag per pixel in row order.
fn pixels(mask: &DustMask) -> Vec<bool> {
    let mut pixels = vec![false; mask.width * mask.height];
    for run in &mask.runs {
        let row = run.y as usize * mask.width;
        pixels[row + run.x_start as usize..row + run.x_end as usize].fill(true);
    }
    pixels
}

/// Time of the candidate steps on a 24 MP frame, CPU and GPU. Run in
/// release mode: `cargo test --release -p inverso-engine --test gpu_defects
/// -- --ignored --nocapture`.
#[test]
#[ignore = "timing on a 24 MP frame; run in release mode"]
fn time_of_the_candidate_steps_on_24_megapixels() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .try_init();
    let Some(gpu) = usable_gpu() else {
        return;
    };
    let base = FilmBase::try_new([0.8, 0.5, 0.3]).expect("a valid film base");
    let tile = synthetic_frame(&base);
    // A 24 MP frame of 4 × 4 tiles (about 6400 × 4800 pixels).
    let (width, height) = (4 * WIDTH, 4 * HEIGHT);
    let mut data = Vec::with_capacity(width * height * CHANNELS);
    for y in 0..height {
        let row = &tile.data()[(y % HEIGHT) * WIDTH * CHANNELS..][..WIDTH * CHANNELS];
        for _ in 0..4 {
            data.extend_from_slice(row);
        }
    }
    let image = LinearImage::try_new(width, height, data).expect("the frame has its size");
    let axis = FilmAxis::Horizontal;
    let scale = PixelScale::from_scan_size(width, height);
    for run in 0..2 {
        let start = std::time::Instant::now();
        let cpu = candidate_masks(&image, &base, axis, scale, None).expect("the CPU never fails");
        let cpu_time = start.elapsed().as_secs_f64();
        let start = std::time::Instant::now();
        let gpu_masks =
            candidate_masks(&image, &base, axis, scale, Some(&gpu)).expect("the GPU filters run");
        let gpu_time = start.elapsed().as_secs_f64();
        println!("run {run}: CPU {cpu_time:.2} s, GPU {gpu_time:.2} s");
        compare_masks(axis, &cpu, &gpu_masks);
    }
}
