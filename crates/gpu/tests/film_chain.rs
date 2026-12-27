//! The film chain on the GPU against the CPU path. Without a usable GPU the tests
//! skip themselves (they pass), so the CI needs no GPU.

use std::sync::atomic::AtomicBool;

use inverso_core::{LinearImage, OutputColorSpace};
use inverso_film_engine::data_source::EmbeddedSource;
use inverso_film_engine::film_chain::FilmChainError;
use inverso_film_engine::math::image::ImageBuf;
use inverso_film_engine::params::RuntimeParams;
use inverso_film_engine::pipeline::Pipeline;
use inverso_film_engine::profile::load_profile_from;
use inverso_gpu::test_utils::usable_gpu;
use inverso_gpu::{FrameImage, FrameJob};

/// Largest permitted differences of the encoded picture, in levels of 255: a little
/// above the largest measured values. The largest one is in almost black pixels of
/// Adobe RGB, where the curve is very steep.
const MAX_LIMIT: f64 = 1.0;
const MEAN_LIMIT: f64 = 0.01;

/// Largest permitted difference of the noise level, as a part of the CPU value.
const NOISE_LIMIT: f64 = 0.05;
/// Largest permitted difference of the mean of a noisy picture, as a part of the
/// noise level: about 4 standard errors of the mean for the test image.
const NOISE_MEAN_LIMIT: f64 = 0.03;

static NO_CANCEL: AtomicBool = AtomicBool::new(false);

const WIDTH: u32 = 600;
const HEIGHT: u32 = 400;

/// Long side of the test image on the film. The pixels have the size of a 24 MP
/// photo on 35 mm film, so the blurs have their usual width.
const FILM_LONG_SIDE_MM: f32 = 35.0 * WIDTH as f32 / 6000.0;

/// A film and its paper, or `None` for a scan of the film.
const FILMS: [(&str, Option<&str>); 3] = [
    ("kodak_portra_400", Some("kodak_portra_endura")),
    ("fujifilm_velvia_100", None),
    ("kodak_doublex", Some("kodak_2302")),
];

const COLOR_SPACES: [(&str, OutputColorSpace); 3] = [
    ("sRGB", OutputColorSpace::Srgb),
    ("Display P3", OutputColorSpace::DisplayP3),
    ("Adobe RGB (1998)", OutputColorSpace::AdobeRgb),
];

/// Turns on the effects of one test case.
type SetEffects = fn(&mut RuntimeParams);

/// The effects without noise. Each case starts with the colors only.
const EFFECTS: [(&str, SetEffects); 6] = [
    ("colors only", |_| {}),
    ("halation", |params| {
        params.film_render.halation.active = true;
    }),
    ("coupler diffusion", |params| {
        params.film_render.dir_couplers.diffusion_size_um = 20.0;
    }),
    ("sharpening", |params| {
        params.scanner.unsharp_mask = [0.7, 0.7]
    }),
    ("wide sharpening", |params| {
        params.scanner.unsharp_mask = [4.0, 0.7]
    }),
    ("highlight boost and lens blur", |params| {
        params.film_render.halation.boost_ev = 1.0;
        params.film_render.halation.protect_ev = 1.0;
        params.camera.lens_blur_um = 5.0;
        params.scanner.lens_blur = 3.5;
    }),
];

/// The settings of `inverso-print` without the effects that depend on neighbor
/// pixels or on noise.
fn colors_only(color_space: &str, scan_film: bool) -> RuntimeParams {
    let mut params = RuntimeParams::default();
    params.io.scan_film = scan_film;
    params.io.output_color_space = color_space.into();
    params.io.output_cctf_encoding = false;
    params.camera.film_format_mm = FILM_LONG_SIDE_MM;
    params.settings.use_enlarger_lut = true;
    params.settings.use_scanner_lut = true;
    params.settings.lut_resolution = 33;
    params.film_render.grain.active = false;
    params.film_render.halation.active = false;
    params.film_render.dir_couplers.diffusion_size_um = 0.0;
    params.print_render.glare.active = false;
    params.scanner.unsharp_mask = [0.0, 0.0];
    params
}

fn pipeline(film: &str, paper: Option<&str>, params: RuntimeParams) -> Pipeline {
    let load = |stock| load_profile_from(&EmbeddedSource, stock).unwrap();
    // The engine always needs a print profile. For a scan, that is the film.
    let print = load(paper.unwrap_or(film));
    Pipeline::new_with_source(load(film), print, params, &EmbeddedSource).unwrap()
}

/// Exposures from black to 5 stops above mid-gray, with neutral and strong colors,
/// hard edges, and small lights.
fn photo() -> ImageBuf {
    let mut image = ImageBuf::new(WIDTH, HEIGHT);
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let exposure = 0.184 * (-9.0 + 14.0 * x as f32 / WIDTH as f32).exp2();
            let color = match y * 8 / HEIGHT {
                0 => [1.0, 1.0, 1.0],
                1 => [1.0, 0.05, 0.05],
                2 => [0.05, 1.0, 0.05],
                3 => [0.05, 0.05, 1.0],
                4 => [1.0, 0.8, 0.6],
                5 => [0.0, 0.0, 0.0],
                _ if (x / 20 + y / 20) % 2 == 0 => [0.9, 0.9, 0.3],
                _ => [0.02, 0.1, 0.15],
            };
            let light = if x % 97 < 3 && y % 61 < 3 { 5.0 } else { 0.0 };
            image.set(x, y, color.map(|value| value * exposure + light));
        }
    }
    image
}

/// Mean and maximum difference of the encoded pictures, in levels of 255. A value
/// that is not a number gives an infinite difference.
fn differences(actual: &ImageBuf, expected: &ImageBuf, space: OutputColorSpace) -> (f64, f64) {
    assert_eq!(actual.data.len(), expected.data.len(), "image sizes differ");
    let level = |value: f32| f64::from(space.encode(value.clamp(0.0, 1.0))) * 255.0;
    let (mut sum, mut max) = (0.0, 0.0_f64);
    for (actual, expected) in actual.data.iter().zip(&expected.data) {
        let difference = (level(*actual) - level(*expected)).abs();
        let difference = if difference.is_nan() {
            f64::INFINITY
        } else {
            difference
        };
        sum += difference;
        max = max.max(difference);
    }
    (sum / actual.data.len() as f64, max)
}

/// Mean and standard deviation of one channel.
fn statistics(image: &ImageBuf, channel: usize) -> (f64, f64) {
    let values = || image.pixels().map(|pixel| f64::from(pixel[channel]));
    let count = image.pixel_count() as f64;
    let mean = values().sum::<f64>() / count;
    let variance = values().map(|value| (value - mean).powi(2)).sum::<f64>() / count;
    (mean, variance.sqrt())
}

#[test]
fn the_gpu_gives_the_picture_of_the_cpu() {
    let Some(gpu) = usable_gpu() else { return };
    let photo = photo();
    let mut failures = Vec::new();
    for (film, paper) in FILMS {
        for (space_name, space) in COLOR_SPACES {
            for (effect, set_effects) in EFFECTS {
                let mut params = colors_only(space_name, paper.is_none());
                set_effects(&mut params);
                let pipeline = pipeline(film, paper, params);
                let expected = pipeline.process(photo.clone());
                let actual = pipeline.process_with(&photo, &gpu, &NO_CANCEL).unwrap();
                let (mean, max) = differences(&actual, &expected, space);
                let result =
                    format!("{film}, {space_name}, {effect}: mean {mean:.4}, max {max:.3}");
                println!("{result}");
                if mean > MEAN_LIMIT || max > MAX_LIMIT {
                    failures.push(result);
                }
            }
        }
    }
    assert!(
        failures.is_empty(),
        "too different:\n{}",
        failures.join("\n")
    );
}

/// The noise has another pattern on the GPU, so only its strength can agree.
#[test]
fn grain_and_glare_have_the_strength_of_the_cpu() {
    let Some(gpu) = usable_gpu() else { return };
    let mut failures = Vec::new();
    let noises: [(&str, SetEffects); 3] = [
        ("grain", |params| params.film_render.grain.active = true),
        // Double strength: each pixel has few particles.
        ("strong grain", |params| {
            params.film_render.grain.active = true;
            params.film_render.grain.agx_particle_area_um2 *= 4.0;
        }),
        ("glare", |params| params.print_render.glare.active = true),
    ];
    for (film, paper) in FILMS {
        for (noise, set_noise) in noises {
            // A scan of the film has no glare.
            if noise == "glare" && paper.is_none() {
                continue;
            }
            for exposure in [0.02, 0.184, 0.8] {
                let mut params = colors_only("sRGB", paper.is_none());
                set_noise(&mut params);
                let pipeline = pipeline(film, paper, params);
                let flat = ImageBuf::from_data(
                    WIDTH,
                    HEIGHT,
                    vec![exposure; (WIDTH * HEIGHT * 3) as usize],
                );
                let expected = pipeline.process(flat.clone());
                let actual = pipeline.process_with(&flat, &gpu, &NO_CANCEL).unwrap();
                for channel in 0..3 {
                    let (cpu_mean, cpu_noise) = statistics(&expected, channel);
                    let (gpu_mean, gpu_noise) = statistics(&actual, channel);
                    let case = format!(
                        "{film}, {noise}, exposure {exposure}, channel {channel}: \
                         mean {cpu_mean:.5} and {gpu_mean:.5}, \
                         noise {cpu_noise:.6} and {gpu_noise:.6}"
                    );
                    println!("{case}");
                    let noise_change = (gpu_noise / cpu_noise - 1.0).abs();
                    let mean_change = (gpu_mean - cpu_mean).abs();
                    let mean_limit = NOISE_MEAN_LIMIT * cpu_noise + MEAN_LIMIT / 255.0;
                    // Also false if the CPU gives no noise.
                    let agrees = noise_change < NOISE_LIMIT && mean_change < mean_limit;
                    if !agrees {
                        failures.push(case);
                    }
                }
            }
        }
    }
    assert!(
        failures.is_empty(),
        "too different:\n{}",
        failures.join("\n")
    );
}

#[test]
fn a_photo_above_the_limit_of_the_gpu_is_too_large() {
    let Some(gpu) = usable_gpu() else { return };
    let pipeline = pipeline(FILMS[0].0, FILMS[0].1, colors_only("sRGB", false));
    // The size check is before the upload, so the photo needs no pixels.
    let photo = ImageBuf {
        width: 1 << 15,
        height: 1 << 15,
        data: Vec::new(),
    };

    let result = pipeline.process_with(&photo, &gpu, &NO_CANCEL);

    assert!(matches!(result, Err(FilmChainError::TooLarge(_))));
}

#[test]
fn a_lost_device_gives_an_error() {
    let Some(gpu) = usable_gpu() else { return };
    let pipeline = pipeline(FILMS[0].0, FILMS[0].1, colors_only("sRGB", false));
    let photo = photo();
    pipeline.process_with(&photo, &gpu, &NO_CANCEL).unwrap();

    let frame = LinearImage::try_new(8, 8, vec![0.5; 8 * 8 * 3]).unwrap();
    let roll_job = FrameJob {
        image: FrameImage::Cpu(&frame),
        flat_field: None,
        crop: None,
        conversion: None,
    };
    gpu.run(&roll_job).unwrap();

    gpu.device().destroy();
    let print = pipeline.process_with(&photo, &gpu, &NO_CANCEL);
    let roll_frame = gpu.run(&roll_job);

    assert!(matches!(print, Err(FilmChainError::Failed(_))));
    assert!(roll_frame.is_err());
}
