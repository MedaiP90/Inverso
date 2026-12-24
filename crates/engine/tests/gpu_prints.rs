//! The digital print of the frame view on the GPU, compared with the CPU.
//! Without a usable GPU the tests skip themselves.

use std::sync::Arc;
use std::time::Instant;

use inverso_core::color::SRGB_TO_XYZ;
use inverso_core::test_utils::{ChannelDifference, uniform_source};
use inverso_core::{LinearImage, Matrix3, PrintSettings};
use inverso_gpu::{GpuContext, PrintConversion, ViewPipeline};
use inverso_print::{LutSize, PreviewLut, digital_matrix, input_matrix};

mod common;

/// Largest difference between the GPU and the CPU: one level of 255.
const MAX_DIFFERENCE: f32 = 1.0 / 255.0;

/// Random camera colors from black to far above the LUT range, with some
/// negative values, as a demosaiced photo can have.
fn random_photo(width: usize, height: usize) -> LinearImage {
    let mut random = uniform_source(3);
    let data = (0..width * height)
        .flat_map(|_| {
            let gain = (random() * 16.0 - 10.0).exp2();
            [random(), random(), random()].map(|value| (value - 0.02) * gain)
        })
        .collect();
    LinearImage::try_new(width, height, data).unwrap()
}

fn conversion(lut: &PreviewLut, camera_to_light: Matrix3) -> PrintConversion {
    PrintConversion {
        camera_to_light,
        colors: Arc::clone(lut.colors()),
        points: lut.points(),
        axis: (PreviewLut::AXIS_START, PreviewLut::AXIS_END),
    }
}

fn camera_to_light(settings: &PrintSettings) -> Matrix3 {
    input_matrix(SRGB_TO_XYZ, settings, 0.0)
}

fn assert_same_picture(
    gpu: &GpuContext,
    view: &mut ViewPipeline,
    photo: &LinearImage,
    (lut, matrix): (&PreviewLut, Matrix3),
    name: &str,
) {
    view.convert_print(gpu.device(), gpu.queue(), &conversion(lut, matrix))
        .unwrap();
    let shown = view.read_display(gpu.device(), gpu.queue()).unwrap();
    let difference = ChannelDifference::between(&lut.apply(photo, &matrix), &shown);
    println!("{name}: {difference:?}");
    assert!(
        difference.max.iter().all(|max| *max <= MAX_DIFFERENCE),
        "{name}: {difference:?}"
    );
}

/// The LUTs change in one pipeline, from small to large and back, so a LUT
/// that stays on the GPU by mistake gives a wrong picture.
#[test]
fn gpu_print_matches_the_cpu_for_each_lut() {
    let Some(gpu) = common::usable_gpu() else {
        return;
    };
    let photo = random_photo(200, 150);
    let mut view = ViewPipeline::new(gpu.device()).unwrap().with_tile_side(64);
    view.upload(gpu.device(), gpu.queue(), &photo).unwrap();
    assert!(view.tiles().len() > 1, "one tile only");

    for (film, size) in [
        ("kodak_portra_400", LutSize::Draft),
        ("kodak_portra_400", LutSize::Fine),
        ("fujifilm_velvia_100", LutSize::Draft),
    ] {
        let mut settings = PrintSettings {
            film: film.into(),
            ..PrintSettings::default()
        };
        let lut = PreviewLut::new(&settings, size).unwrap();
        for exposure in [0.0, 1.5] {
            settings.exposure = exposure;
            settings.temperature = exposure / 3.0;
            assert_same_picture(
                &gpu,
                &mut view,
                &photo,
                (&lut, camera_to_light(&settings)),
                &format!("{film}, {size:?}, {exposure:+} stops"),
            );
        }
    }
}

#[test]
fn gpu_digital_photo_matches_the_cpu() {
    let Some(gpu) = common::usable_gpu() else {
        return;
    };
    let photo = random_photo(64, 48);
    let mut view = ViewPipeline::new(gpu.device()).unwrap();
    view.upload(gpu.device(), gpu.queue(), &photo).unwrap();
    let matrix = digital_matrix(SRGB_TO_XYZ, &PrintSettings::default(), 0.0);
    let lut = PreviewLut::digital();

    assert_same_picture(&gpu, &mut view, &photo, (&lut, matrix), "digital photo");
}

#[test]
fn a_lut_with_a_wrong_size_is_an_error_and_the_next_print_works() {
    let Some(gpu) = common::usable_gpu() else {
        return;
    };
    let photo = random_photo(32, 32);
    let mut view = ViewPipeline::new(gpu.device()).unwrap();
    view.upload(gpu.device(), gpu.queue(), &photo).unwrap();
    let settings = PrintSettings::default();
    let lut = PreviewLut::new(&settings, LutSize::Draft).unwrap();
    let matrix = camera_to_light(&settings);
    let wrong = PrintConversion {
        points: lut.points() + 1,
        ..conversion(&lut, matrix)
    };

    let result = view.convert_print(gpu.device(), gpu.queue(), &wrong);

    assert!(result.is_err());
    assert_same_picture(&gpu, &mut view, &photo, (&lut, matrix), "after an error");
}

/// Time of the proxy conversion after an exposure change. Run in release
/// mode: `cargo test --release -p inverso-engine --test gpu_prints --
/// --ignored --nocapture`.
#[test]
#[ignore = "timing; run in release mode"]
fn time_of_an_exposure_change() {
    const CHANGES: u32 = 100;
    let Some(gpu) = common::usable_gpu() else {
        return;
    };
    let photo = random_photo(1600, 1067);
    let mut view = ViewPipeline::new(gpu.device()).unwrap();
    view.upload(gpu.device(), gpu.queue(), &photo).unwrap();
    for size in [LutSize::Draft, LutSize::Fine] {
        let lut = PreviewLut::new(&PrintSettings::default(), size).unwrap();
        let convert = |view: &mut ViewPipeline, exposure| {
            let settings = PrintSettings {
                exposure,
                ..PrintSettings::default()
            };
            let conversion = conversion(&lut, camera_to_light(&settings));
            view.convert_print(gpu.device(), gpu.queue(), &conversion)
                .unwrap();
        };
        let start = Instant::now();
        convert(&mut view, 0.0);
        let first = start.elapsed();
        // The read-back waits for all conversions before it.
        view.read_display(gpu.device(), gpu.queue()).unwrap();
        let start = Instant::now();
        view.read_display(gpu.device(), gpu.queue()).unwrap();
        let read_back = start.elapsed();
        let start = Instant::now();
        for change in 0..CHANGES {
            convert(&mut view, change as f32 / CHANGES as f32);
        }
        let submitted = start.elapsed() / CHANGES;
        view.read_display(gpu.device(), gpu.queue()).unwrap();
        let finished = start.elapsed().saturating_sub(read_back) / CHANGES;
        println!(
            "{size:?}: first call with LUT copy {first:.2?}; one change: {submitted:.2?} in the call, {finished:.2?} with the GPU work"
        );
    }
}
