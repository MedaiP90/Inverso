//! Full render of a digital photo: film, paper, and encoded output image.

use std::sync::atomic::AtomicBool;

use inverso_core::{CameraImage, LinearImage, OutputColorSpace, PrintSettings, downscale};
use inverso_film_engine::film_chain::{FilmChain, FilmChainError};
use inverso_film_engine::params::RuntimeParams;
use rayon::prelude::*;

use crate::input::{apply_input_matrix, input_matrix};
use crate::params::{runtime_params, with_live_tables};
use crate::simulation::Simulation;
use crate::{Film, OutputPath, Paper, PrintError};

/// Which effects a render has.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Effects {
    /// Grain, halation, and all other effects of the film and the paper, if the
    /// settings of the print have them on.
    #[default]
    All,
    /// Each pixel depends only on its own color.
    ColorsOnly,
}

/// The picture that a [`Printer`] makes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PrintOutput {
    /// Color space of the picture. ProPhoto RGB is not available.
    pub color_space: OutputColorSpace,
    /// Long side of the photo on the film in mm. It sets the size of the
    /// grain and the halation. A part of a photo has a part of this length.
    pub film_long_side_mm: f32,
    pub effects: Effects,
    /// Size of the photo that the printer gets, as a part of its size at full
    /// resolution. The engine measures some effects in pixels, and this makes
    /// them as wide as on the print at full resolution.
    pub photo_scale: f32,
    /// Largest long side of the picture in pixels, or `None` for the size of
    /// the photo. The effects do not depend on it.
    pub long_side: Option<usize>,
}

impl Default for PrintOutput {
    /// An sRGB picture of a full 35mm frame, with all effects.
    fn default() -> Self {
        Self {
            color_space: OutputColorSpace::Srgb,
            film_long_side_mm: 36.0,
            effects: Effects::All,
            photo_scale: 1.0,
            long_side: None,
        }
    }
}

/// Prints digital photos with one set of settings.
pub struct Printer {
    simulation: Simulation,
    settings: PrintSettings,
    color_space: OutputColorSpace,
    long_side: Option<usize>,
}

impl Printer {
    /// Prepares the film and the paper. This finds each error of the
    /// settings before the first photo.
    ///
    /// # Errors
    ///
    /// Returns an error if the film or the paper is unknown, or if the color
    /// space is ProPhoto RGB.
    pub fn new(settings: &PrintSettings, output: &PrintOutput) -> Result<Self, PrintError> {
        Self::with_params(settings, output, |params| params)
    }

    /// Prepares a print with a small color error in much less time, for a
    /// preview that follows a control.
    pub(crate) fn live(settings: &PrintSettings, output: &PrintOutput) -> Result<Self, PrintError> {
        Self::with_params(settings, output, with_live_tables)
    }

    fn with_params(
        settings: &PrintSettings,
        output: &PrintOutput,
        change: impl FnOnce(RuntimeParams) -> RuntimeParams,
    ) -> Result<Self, PrintError> {
        let (film, paper) = film_and_paper(settings)?;
        let params = change(runtime_params(settings, film.output_path(), output)?);
        Ok(Self {
            simulation: Simulation::new(film, paper, params)?,
            settings: settings.clone(),
            color_space: output.color_space,
            long_side: output.long_side,
        })
    }

    /// Finds the same errors as [`Printer::new`], without the time that the
    /// preparation needs.
    ///
    /// # Errors
    ///
    /// The same as [`Printer::new`].
    pub fn check(settings: &PrintSettings, output: &PrintOutput) -> Result<(), PrintError> {
        let (film, _) = film_and_paper(settings)?;
        runtime_params(settings, film.output_path(), output)?;
        Ok(())
    }

    /// Prints `photo` and returns the picture with encoded values in 0.0–1.0.
    ///
    /// `auto_exposure` is the result of [`auto_exposure`](crate::auto_exposure)
    /// in stops. A photo of 24 megapixels needs about 2.4 GB of memory.
    ///
    /// # Errors
    ///
    /// Returns an error if the image is too large for the engine.
    pub fn print(&self, photo: CameraImage, auto_exposure: f32) -> Result<LinearImage, PrintError> {
        self.expose(self.light(photo, auto_exposure)?)
    }

    /// The same as [`Printer::print`], but on the GPU `chain`. If `chain` gives
    /// no picture, the CPU makes it, and the second value tells why. `cancel` stops
    /// the work of `chain`. The CPU does not stop.
    ///
    /// The grain and the glare have the same strength as on the CPU, but another
    /// pattern.
    ///
    /// # Errors
    ///
    /// The same as [`Printer::print`], and [`PrintError::Cancelled`] after a cancel.
    /// An error of `chain` is not an error of the print.
    pub fn print_on(
        &self,
        chain: &dyn FilmChain,
        photo: CameraImage,
        auto_exposure: f32,
        cancel: &AtomicBool,
    ) -> Result<(LinearImage, Option<FilmChainError>), PrintError> {
        let light = self.light(photo, auto_exposure)?;
        let (picture, error) = self.simulation.run_on(chain, light, cancel)?;
        Ok((self.finish(picture)?, error))
    }

    /// The light of `photo` on the film, in linear ProPhoto RGB.
    fn light(&self, photo: CameraImage, auto_exposure: f32) -> Result<LinearImage, PrintError> {
        let matrix = input_matrix(photo.camera_to_xyz, &self.settings, auto_exposure);
        apply_input_matrix(photo.image, &matrix)
    }

    /// Prints `light`, linear ProPhoto RGB with no negative value, and returns
    /// the picture with encoded values.
    pub(crate) fn expose(&self, light: LinearImage) -> Result<LinearImage, PrintError> {
        self.finish(self.simulation.run(light)?)
    }

    /// Gives the linear `picture` its final size and its encoding.
    fn finish(&self, picture: LinearImage) -> Result<LinearImage, PrintError> {
        encode(limit_size(picture, self.long_side), self.color_space)
    }
}

/// The film of `settings` and the paper that it is printed on. The paper is
/// `None` for a film that is already a positive.
pub(crate) fn film_and_paper(
    settings: &PrintSettings,
) -> Result<(&'static Film, Option<&'static Paper>), PrintError> {
    let film = Film::by_id(&settings.film)?;
    let paper = match (film.output_path(), &settings.paper) {
        (OutputPath::DirectScan, _) => None,
        (OutputPath::Print { .. }, Some(id)) => Some(Paper::by_id(id)?),
        (OutputPath::Print { default_paper }, None) => Some(default_paper),
    };
    Ok((film, paper))
}

/// The text that tells which film and paper a print simulates, for example
/// "Film simulation: Kodak Portra 400 on Kodak Professional Portra Endura (spektrafilm)". A
/// film that is already a positive has no paper.
///
/// # Errors
///
/// Returns an error if the film or the paper is unknown.
pub fn simulation_text(settings: &PrintSettings) -> Result<String, PrintError> {
    let (film, paper) = film_and_paper(settings)?;
    let paper = paper.map_or_else(String::new, |paper| format!(" on {}", paper.name()));
    Ok(format!(
        "Film simulation: {}{paper} (spektrafilm)",
        film.name()
    ))
}

/// Downscales the linear `picture` if it is larger than `long_side`. Encoded
/// values would make fine bright details too dark.
fn limit_size(picture: LinearImage, long_side: Option<usize>) -> LinearImage {
    match long_side {
        Some(long_side) if picture.width().max(picture.height()) > long_side => {
            // The large picture has these limits too, so both sizes agree.
            let limited = picture.map_pixels(|rgb| rgb.map(|value| value.clamp(0.0, 1.0)));
            downscale(&limited, long_side)
        }
        _ => picture,
    }
}

/// Applies the transfer function of `space` in place.
fn encode(image: LinearImage, space: OutputColorSpace) -> Result<LinearImage, PrintError> {
    let (width, height) = (image.width(), image.height());
    let mut data = image.into_data();
    data.par_iter_mut()
        .for_each(|value| *value = space.encode(value.clamp(0.0, 1.0)));
    Ok(LinearImage::try_new(width, height, data)?)
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::atomic::Ordering;

    use inverso_core::color::{SRGB_TO_XYZ, srgb_decode};
    use inverso_film_engine::film_chain::FilmChainParams;
    use inverso_film_engine::math::image::ImageBuf;

    use super::*;
    use crate::test_utils::FailingChain;
    use crate::{films, papers};

    /// Linear value of mid-gray in the engine.
    pub(crate) const MID_GRAY: f32 = 0.184;

    pub(crate) const NEGATIVE: &str = "kodak_portra_400";
    pub(crate) const SLIDE: &str = "fujifilm_velvia_100";

    /// Films with reference files.
    const REFERENCE_FILMS: [&str; 3] = [NEGATIVE, "kodak_vision3_500t", SLIDE];
    /// The output color spaces with the names of the reference files.
    const SPACES: [(OutputColorSpace, &str); 3] = [
        (OutputColorSpace::Srgb, "srgb"),
        (OutputColorSpace::DisplayP3, "display_p3"),
        (OutputColorSpace::AdobeRgb, "adobe_rgb"),
    ];
    const CHART_SIZE: (usize, usize) = (64, 48);

    // All limits are levels of 255.
    const ENGINE_LIMIT: f32 = 0.05;
    const FULL_PATH_LIMIT: f32 = 0.15;
    const TABLE_LIMIT: f32 = 0.1;

    pub(crate) const COLORS_ONLY: PrintOutput = PrintOutput {
        color_space: OutputColorSpace::Srgb,
        film_long_side_mm: 36.0,
        effects: Effects::ColorsOnly,
        photo_scale: 1.0,
        long_side: None,
    };

    /// A photo in linear sRGB.
    pub(crate) fn photo(image: LinearImage) -> CameraImage {
        CameraImage {
            image,
            camera_to_xyz: SRGB_TO_XYZ,
        }
    }

    pub(crate) fn gray_photo(width: usize, height: usize, level: f32) -> CameraImage {
        photo(LinearImage::try_new(width, height, vec![level; width * height * 3]).unwrap())
    }

    /// Prints one gray pixel for each level with the exact colors.
    pub(crate) fn print_grays(settings: &PrintSettings, levels: &[f32]) -> Vec<[f32; 3]> {
        let data = levels.iter().flat_map(|level| [*level; 3]).collect();
        let row = photo(LinearImage::try_new(levels.len(), 1, data).unwrap());
        let picture = print(settings, &COLORS_ONLY, row);
        (0..levels.len())
            .map(|x| picture.pixel(x, 0).unwrap())
            .collect()
    }

    /// The linear picture of one gray pixel for each level, before the
    /// limits of the output encoding.
    fn engine_output(settings: &PrintSettings, levels: &[f32]) -> LinearImage {
        let data = levels.iter().flat_map(|level| [*level; 3]).collect();
        let light = LinearImage::try_new(levels.len(), 1, data).unwrap();
        let printer = Printer::new(settings, &COLORS_ONLY).unwrap();
        printer.simulation.run(light).unwrap()
    }

    fn print(settings: &PrintSettings, output: &PrintOutput, photo: CameraImage) -> LinearImage {
        let printer = Printer::new(settings, output).unwrap();
        printer.print(photo, 0.0).unwrap()
    }

    /// The output for a part of a 24 megapixel photo with `width` pixels, so
    /// the grain has its real size.
    fn photo_part(width: usize) -> PrintOutput {
        PrintOutput {
            film_long_side_mm: 36.0 * width as f32 / 6000.0,
            ..PrintOutput::default()
        }
    }

    pub(crate) fn on_film(film: &str) -> PrintSettings {
        PrintSettings {
            film: film.into(),
            ..PrintSettings::default()
        }
    }

    pub(crate) fn default_paper(film: &Film) -> Option<&'static Paper> {
        match film.output_path() {
            OutputPath::Print { default_paper } => Some(default_paper),
            OutputPath::DirectScan => None,
        }
    }

    fn mid_gray_mean(settings: &PrintSettings) -> f32 {
        let [rgb] = print_grays(settings, &[MID_GRAY])[..] else {
            panic!("one gray gives one pixel");
        };
        rgb.iter().sum::<f32>() / 3.0
    }

    fn read_chart(name: &str) -> LinearImage {
        let path = format!(
            "{}/../film-engine/tests/reference/{name}.f32",
            env!("CARGO_MANIFEST_DIR")
        );
        let bytes = std::fs::read(&path).unwrap_or_else(|error| panic!("{path}: {error}"));
        let (values, _) = bytes.as_chunks();
        let data = values
            .iter()
            .map(|value| f32::from_le_bytes(*value))
            .collect();
        LinearImage::try_new(CHART_SIZE.0, CHART_SIZE.1, data).unwrap()
    }

    /// Largest difference in levels of 255. A value that is not a number
    /// gives an infinite difference.
    fn max_difference(a: &LinearImage, b: &LinearImage) -> f32 {
        assert_eq!((a.width(), a.height()), (b.width(), b.height()));
        let differences = a.data().iter().zip(b.data()).map(|(a, b)| (a - b).abs());
        differences
            .map(|d| if d.is_nan() { f32::INFINITY } else { d * 255.0 })
            .fold(0.0, f32::max)
    }

    /// Standard deviation of the green channel.
    fn noise(image: &LinearImage) -> f32 {
        let green = || image.data().iter().skip(1).step_by(3);
        let count = green().count() as f32;
        let mean = green().sum::<f32>() / count;
        (green().map(|value| (value - mean).powi(2)).sum::<f32>() / count).sqrt()
    }

    #[test]
    fn colors_agree_with_the_reference() {
        let chart = read_chart("input");
        for id in REFERENCE_FILMS {
            let film = Film::by_id(id).unwrap();
            for (color_space, suffix) in SPACES {
                let output = PrintOutput {
                    color_space,
                    ..COLORS_ONLY
                };
                let mut params = runtime_params(&on_film(id), film.output_path(), &output).unwrap();
                params.io.input_color_space = "sRGB".into();

                let actual = Simulation::new(film, default_paper(film), params)
                    .unwrap()
                    .run(chart.clone())
                    .unwrap();

                let difference = max_difference(&actual, &read_chart(&format!("{id}.{suffix}")));
                println!("{id}, {suffix}: {difference}");
                assert!(difference <= ENGINE_LIMIT, "{id}, {suffix}: {difference}");
            }
        }
    }

    #[test]
    fn full_path_agrees_with_the_reference() {
        let chart = photo(read_chart("input"));
        for id in REFERENCE_FILMS {
            for (color_space, suffix) in SPACES {
                let output = PrintOutput {
                    color_space,
                    ..COLORS_ONLY
                };
                let actual = print(&on_film(id), &output, chart.clone());

                let reference = read_chart(&format!("{id}.{suffix}"));
                let expected = encode(reference, color_space).unwrap();
                let difference = max_difference(&actual, &expected);
                println!("{id}, {suffix}: {difference}");
                assert!(
                    difference <= FULL_PATH_LIMIT,
                    "{id}, {suffix}: {difference}"
                );
            }
        }
    }

    #[test]
    fn tables_give_the_same_picture_as_the_exact_calculation() {
        for id in [NEGATIVE, SLIDE] {
            let film = Film::by_id(id).unwrap();
            // Strong grain at the real pixel size moves the densities to the
            // ends of the tables.
            let with_tables =
                runtime_params(&on_film(id), film.output_path(), &photo_part(CHART_SIZE.0))
                    .unwrap();
            for exposure in [-3.0, 0.0, 3.0] {
                let settings = PrintSettings {
                    exposure,
                    ..on_film(id)
                };
                let matrix = input_matrix(SRGB_TO_XYZ, &settings, 0.0);
                let light = apply_input_matrix(read_chart("input"), &matrix).unwrap();
                let mut exact = with_tables.clone();
                exact.settings.use_enlarger_lut = false;
                exact.settings.use_scanner_lut = false;

                let [a, b] = [with_tables.clone(), exact].map(|params| {
                    let picture = Simulation::new(film, default_paper(film), params)
                        .unwrap()
                        .run(light.clone())
                        .unwrap();
                    encode(picture, OutputColorSpace::Srgb).unwrap()
                });

                let difference = max_difference(&a, &b);
                println!("{id}, {exposure:+} stops: {difference}");
                assert!(
                    difference <= TABLE_LIMIT,
                    "{id}, {exposure} stops: {difference}"
                );
            }
        }
    }

    #[test]
    fn more_exposure_makes_the_picture_brighter_for_each_film() {
        films().par_iter().for_each(|film| {
            let normal = on_film(film.id());
            let brighter = PrintSettings {
                exposure: 1.0,
                ..normal.clone()
            };
            let (normal, brighter) = (mid_gray_mean(&normal), mid_gray_mean(&brighter));
            assert!(
                brighter > normal + 0.01,
                "{}: {normal}, {brighter}",
                film.name()
            );
        });
    }

    #[test]
    fn more_print_exposure_makes_the_print_brighter() {
        let brighter = PrintSettings {
            print_exposure: 1.0,
            ..PrintSettings::default()
        };

        assert!(mid_gray_mean(&brighter) > mid_gray_mean(&PrintSettings::default()) + 0.1);
    }

    #[test]
    fn a_positive_filter_gives_its_own_color() {
        let [normal] = print_grays(&PrintSettings::default(), &[MID_GRAY])[..] else {
            panic!("one gray gives one pixel");
        };
        let magenta = PrintSettings {
            filter_magenta: 20.0,
            ..PrintSettings::default()
        };
        let yellow = PrintSettings {
            filter_yellow: 20.0,
            ..PrintSettings::default()
        };
        // Magenta is the opposite of green, and yellow is the opposite of blue.
        let [_, green, _] = print_grays(&magenta, &[MID_GRAY])[0];
        let [_, _, blue] = print_grays(&yellow, &[MID_GRAY])[0];

        assert!(green < normal[1] - 0.02, "{green}, {normal:?}");
        assert!(blue < normal[2] - 0.02, "{blue}, {normal:?}");
    }

    #[test]
    fn filters_at_the_ends_of_the_range_give_finite_values() {
        let (min, max) = PrintSettings::FILTER_RANGE;
        // Black, mid-gray, and light far above white.
        let levels = [0.0, MID_GRAY / 64.0, MID_GRAY, MID_GRAY * 64.0];
        films()
            .par_iter()
            .filter(|film| default_paper(film).is_some())
            .flat_map(|film| papers().par_iter().map(move |paper| (film, paper)))
            .for_each(|(film, paper)| {
                // The most and the least light that the filters can give.
                for filter in [min, max] {
                    let settings = PrintSettings {
                        paper: Some(paper.id().into()),
                        filter_magenta: filter,
                        filter_yellow: filter,
                        ..on_film(film.id())
                    };
                    // The output encoding would hide an infinite value.
                    let output = engine_output(&settings, &levels);
                    assert!(
                        output.data().iter().all(|value| value.is_finite()),
                        "{} on {}, filters {filter}: {output:?}",
                        film.name(),
                        paper.name()
                    );
                }
            });
    }

    #[test]
    fn grain_amount_scales_the_noise() {
        // The scan of a slide has no glare, so the grain is the only noise.
        let render = |grain| {
            let settings = PrintSettings {
                grain,
                ..on_film(SLIDE)
            };
            print(&settings, &photo_part(128), gray_photo(128, 128, MID_GRAY))
        };
        let none = render(0.0);

        assert_eq!(none, render(0.0));
        assert!(noise(&none) < 1e-4, "{}", noise(&none));
        let ratio = noise(&render(2.0)) / noise(&render(1.0));
        assert!((1.8..2.2).contains(&ratio), "{ratio}");
    }

    #[test]
    fn a_chain_without_a_picture_gives_the_picture_of_the_cpu() {
        let output = PrintOutput {
            long_side: Some(16),
            ..photo_part(32)
        };
        let printer = Printer::new(&on_film(NEGATIVE), &output).unwrap();
        let photo = gray_photo(32, 16, MID_GRAY);
        let expected = printer.print(photo.clone(), 0.5).unwrap();
        for error in [
            FilmChainError::TooLarge("fake".into()),
            FilmChainError::Failed("fake".into()),
        ] {
            let chain = FailingChain(error.clone());

            let cancel = AtomicBool::new(false);
            let print = printer
                .print_on(&chain, photo.clone(), 0.5, &cancel)
                .unwrap();

            assert_eq!(print, (expected.clone(), Some(error)));
        }
    }

    #[test]
    fn a_cancelled_chain_does_not_start_the_cpu() {
        /// A GPU that fails at the same time as the cancel.
        struct CancelledChain(FilmChainError);

        impl FilmChain for CancelledChain {
            fn run(
                &self,
                _: &FilmChainParams<'_>,
                cancel: &AtomicBool,
            ) -> Result<ImageBuf, FilmChainError> {
                cancel.store(true, Ordering::Relaxed);
                Err(self.0.clone())
            }
        }

        let printer = Printer::new(&on_film(NEGATIVE), &photo_part(32)).unwrap();
        for error in [
            FilmChainError::Cancelled,
            FilmChainError::Failed("fake".into()),
        ] {
            let photo = gray_photo(32, 16, MID_GRAY);
            let print =
                printer.print_on(&CancelledChain(error), photo, 0.5, &AtomicBool::new(false));

            assert!(matches!(print, Err(PrintError::Cancelled)));
        }
    }

    #[test]
    fn small_picture_is_the_large_picture_downscaled_in_linear_light() {
        let space = OutputColorSpace::Srgb;
        // Columns of black and white: encoded values have another mean.
        let data = (0..64 * 32).flat_map(|i| [(i % 2) as f32; 3]).collect();
        let stripes = photo(LinearImage::try_new(64, 32, data).unwrap());
        let small = PrintOutput {
            long_side: Some(16),
            ..photo_part(64)
        };

        let large = print(&on_film(NEGATIVE), &photo_part(64), stripes.clone());
        let actual = print(&on_film(NEGATIVE), &small, stripes);

        let linear = large.map_pixels(|rgb| rgb.map(srgb_decode));
        let expected = encode(downscale(&linear, 16), space).unwrap();
        assert_eq!((actual.width(), actual.height()), (16, 8));
        let difference = max_difference(&actual, &expected);
        assert!(difference < 0.01, "{difference}");
    }

    #[test]
    fn gray_stays_gray_in_each_color_space() {
        for (color_space, name) in SPACES {
            for id in [NEGATIVE, SLIDE] {
                let output = PrintOutput {
                    color_space,
                    ..COLORS_ONLY
                };
                let picture = print(&on_film(id), &output, gray_photo(1, 1, MID_GRAY));
                let rgb = picture.pixel(0, 0).unwrap();
                let max = rgb.iter().copied().fold(f32::MIN, f32::max);
                let min = rgb.iter().copied().fold(f32::MAX, f32::min);
                println!("{id}, {name}: {rgb:?}");
                assert!((max - min) * 255.0 < 3.0, "{id}, {name}: {rgb:?}");
            }
        }
    }

    #[test]
    fn prophoto_output_is_an_error() {
        let output = PrintOutput {
            color_space: OutputColorSpace::ProPhoto,
            ..PrintOutput::default()
        };

        let error = Printer::new(&PrintSettings::default(), &output).err();

        assert!(matches!(error, Some(PrintError::UnsupportedColorSpace)));
    }

    #[test]
    fn the_simulation_text_names_a_paper_only_for_a_print() {
        let text = |film| simulation_text(&on_film(film)).unwrap();
        assert_eq!(
            text(NEGATIVE),
            "Film simulation: Kodak Portra 400 on Kodak Professional Portra Endura (spektrafilm)"
        );
        let slide = PrintSettings {
            paper: Some("kodak_portra_endura".into()),
            ..on_film(SLIDE)
        };
        assert_eq!(
            simulation_text(&slide).unwrap(),
            "Film simulation: Fujifilm Velvia 100 (spektrafilm)"
        );
    }

    #[test]
    fn unknown_film_and_paper_are_errors() {
        let paper = PrintSettings {
            paper: Some("no_paper".into()),
            ..PrintSettings::default()
        };
        let output = PrintOutput::default();

        assert!(matches!(
            Printer::new(&on_film("no_film"), &output).err(),
            Some(PrintError::UnknownFilm(id)) if id == "no_film"
        ));
        assert!(matches!(
            Printer::new(&paper, &output).err(),
            Some(PrintError::UnknownPaper(id)) if id == "no_paper"
        ));
    }

    #[test]
    fn a_slide_film_ignores_the_paper() {
        let with_paper = PrintSettings {
            paper: Some("kodak_2383".into()),
            ..on_film(SLIDE)
        };

        assert_eq!(
            print_grays(&with_paper, &[MID_GRAY]),
            print_grays(&on_film(SLIDE), &[MID_GRAY])
        );
    }
}
