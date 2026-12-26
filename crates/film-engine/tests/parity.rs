//! Compare the renders of the engine with the Python reference.
//!
//! `tests/reference/README.md` tells where the reference files come from. Never
//! make these files with this engine.

use std::fs;
use std::path::Path;

use inverso_film_engine::backend::cpu_backend::CpuBackend;
use inverso_film_engine::data_source::{DataSource, EmbeddedSource};
use inverso_film_engine::math::image::ImageBuf;
use inverso_film_engine::math::precision::{from_f32, to_f64};
use inverso_film_engine::params::RuntimeParams;
use inverso_film_engine::pipeline::Pipeline;
use inverso_film_engine::profile::{Profile, load_profile_from};
use rayon::prelude::*;

const WIDTH: u32 = 64;
const HEIGHT: u32 = 48;
const COLOR_FILM_COUNT: usize = 20;

/// File name suffix and engine name of each output color space.
const OUTPUT_SPACES: [(&str, &str); 3] = [
    ("srgb", "sRGB"),
    ("display_p3", "Display P3"),
    ("adobe_rgb", "Adobe RGB (1998)"),
];

/// Largest permitted difference, in levels of 255.
const CPU_MAX_LIMIT: f64 = 0.05;

/// Largest difference between two images, in levels of 255. A value that is not a
/// number gives an infinite difference.
fn max_difference(actual: &ImageBuf, expected: &ImageBuf) -> f64 {
    assert_eq!(actual.data.len(), expected.data.len(), "image sizes differ");
    actual
        .data
        .iter()
        .zip(&expected.data)
        .map(|(a, b)| (to_f64(*a) - to_f64(*b)).abs() * 255.0)
        .map(|level| if level.is_nan() { f64::INFINITY } else { level })
        .fold(0.0, f64::max)
}

fn read_image(file_name: &str) -> ImageBuf {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/reference")
        .join(file_name);
    let bytes = fs::read(&path).unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
    let data = bytes
        .as_chunks()
        .0
        .iter()
        .map(|value| from_f32(f32::from_le_bytes(*value)))
        .collect();
    ImageBuf::from_data(WIDTH, HEIGHT, data)
}

fn load(stock: &str) -> Profile {
    load_profile_from(&EmbeddedSource, stock).unwrap()
}

/// Stocks of the color films, without the print materials.
fn color_films() -> Vec<String> {
    let mut stocks = EmbeddedSource.profile_stocks().unwrap();
    stocks.retain(|stock| {
        let profile = load(stock);
        profile.is_filming() && profile.is_color()
    });
    stocks
}

/// The same settings as `render` in `make_reference.py`.
fn reference_params(film: &Profile, output_space: &str) -> RuntimeParams {
    let mut params = RuntimeParams::default();
    params.io.scan_film = film.info.target_print.is_none();
    params.io.input_color_space = "sRGB".into();
    params.io.input_cctf_decoding = false;
    params.io.output_color_space = output_space.into();
    params.io.output_cctf_encoding = false;
    params.camera.auto_exposure = false;
    params.camera.lens_blur_um = 0.0;
    params.enlarger.lens_blur = 0.0;
    params.scanner.lens_blur = 0.0;
    params.scanner.unsharp_mask = [0.0, 0.0];
    params.film_render.grain.active = false;
    params.film_render.halation.active = false;
    params.film_render.glare.active = false;
    params.print_render.glare.active = false;
    // A size of 0 also disables the exponential tail of the coupler blur.
    params.film_render.dir_couplers.diffusion_size_um = 0.0;
    params
}

fn reference_pipeline(film: &str, output_space: &str) -> Pipeline {
    let film = load(film);
    let print = match &film.info.target_print {
        Some(stock) => load(stock),
        None => film.clone(),
    };
    let params = reference_params(&film, output_space);
    Pipeline::new_with_source(film, print, params, &EmbeddedSource).unwrap()
}

#[test]
fn cpu_matches_python_reference() {
    let films = color_films();
    assert_eq!(films.len(), COLOR_FILM_COUNT, "unexpected films: {films:?}");
    let input = read_image("input.f32");

    let results: Vec<(String, f64)> = films
        .par_iter()
        .flat_map(|film| OUTPUT_SPACES.par_iter().map(move |space| (film, space)))
        .map(|(film, (suffix, output_space))| {
            let expected = read_image(&format!("{film}.{suffix}.f32"));
            let output = reference_pipeline(film, output_space).process(input.clone(), &CpuBackend);
            let difference = max_difference(&output, &expected);
            (format!("{film}, {output_space}"), difference)
        })
        .collect();

    let largest = results.iter().map(|(_, max)| *max).fold(0.0, f64::max);
    println!("largest CPU difference from Python: {largest:.6} levels");
    let failures: Vec<String> = results
        .iter()
        .filter(|(_, max)| *max > CPU_MAX_LIMIT)
        .map(|(case, max)| format!("{case}: maximum difference {max:.4} levels"))
        .collect();
    assert!(
        failures.is_empty(),
        "{} of {} renders are above {CPU_MAX_LIMIT} levels:\n{}",
        failures.len(),
        results.len(),
        failures.join("\n")
    );
}
