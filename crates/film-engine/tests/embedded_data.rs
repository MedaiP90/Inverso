//! Tests of the data in the binary against the files in `data/`.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use inverso_film_engine::Error;
use inverso_film_engine::backend::cpu_backend::CpuBackend;
use inverso_film_engine::data_source::{DataSource, EmbeddedSource};
use inverso_film_engine::math::image::ImageBuf;
use inverso_film_engine::params::RuntimeParams;
use inverso_film_engine::pipeline::Pipeline;
use inverso_film_engine::profile::load_profile_from;

const FILM: &str = "kodak_portra_400";
const PRINT: &str = "kodak_portra_endura";
const IMAGE_SIZE: u32 = 16;

/// The stock of each profile file in the data folder, in alphabetical order.
fn data_folder_stocks() -> Vec<String> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("data/profiles");
    let mut stocks: Vec<String> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "json")
        })
        .map(|path| path.file_stem().unwrap().to_str().unwrap().to_owned())
        .collect();
    stocks.sort();
    stocks
}

fn pipeline(source: &dyn DataSource, params: RuntimeParams) -> Result<Pipeline, Error> {
    let film = load_profile_from(source, FILM).unwrap();
    let print = load_profile_from(source, PRINT).unwrap();
    Pipeline::new_with_source(film, print, params, source)
}

/// A color gradient, so that the render uses many cells of the spectral table.
fn gradient() -> ImageBuf {
    let size = f64::from(IMAGE_SIZE);
    let mut data = Vec::new();
    for y in 0..IMAGE_SIZE {
        for x in 0..IMAGE_SIZE {
            let (red, green) = (f64::from(x) / size, f64::from(y) / size);
            data.extend([red, green, 1.0 - red].map(|value| value as f32));
        }
    }
    ImageBuf::from_data(IMAGE_SIZE, IMAGE_SIZE, data)
}

fn render(source: &dyn DataSource) -> ImageBuf {
    let mut params = RuntimeParams::default();
    // Random effects are not part of this comparison.
    params.film_render.grain.active = false;
    params.print_render.glare.active = false;
    pipeline(source, params)
        .unwrap()
        .process(gradient(), &CpuBackend)
}

fn enter_empty_folder() {
    let folder = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("empty_working_folder");
    fs::create_dir_all(&folder).unwrap();
    assert_eq!(
        fs::read_dir(&folder).unwrap().count(),
        0,
        "folder is not empty"
    );
    env::set_current_dir(folder).unwrap();
}

#[test]
fn render_does_not_depend_on_the_working_folder() {
    let expected = render(&EmbeddedSource);
    enter_empty_folder();

    let actual = render(&EmbeddedSource);

    assert!(actual.data == expected.data, "the renders are different");
}

#[test]
fn embedded_profiles_are_the_profiles_of_the_data_folder() {
    assert_eq!(
        EmbeddedSource.profile_stocks().unwrap(),
        data_folder_stocks(),
        "update the table of embedded files in data_source.rs"
    );
}
