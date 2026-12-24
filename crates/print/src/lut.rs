//! The preview LUT: the colors of a film and a paper in a 3D table, fast
//! enough for a preview that follows a control.

use std::sync::{Arc, LazyLock};

use inverso_core::color::{acescct_decode, acescct_encode};
use inverso_core::{CHANNELS, LinearImage, Matrix3, OutputColorSpace, PrintSettings};

use crate::render::film_and_paper;
use crate::{Effects, PrintError, PrintOutput, Printer};

/// LUTs that a [`LutCache`] keeps. A LUT with 65 points needs 3.3 MB.
const CACHED_LUTS: usize = 8;

/// The number of points of a [`PreviewLut`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LutSize {
    /// 33 points per side from a faster and less exact calculation, for the
    /// time while a control moves.
    Live,
    /// 33 points per side, for thumbnails.
    Draft,
    /// 65 points per side, for the time after a control stops.
    Fine,
}

impl LutSize {
    /// Points on each of the three axes.
    pub fn points(self) -> usize {
        match self {
            Self::Live | Self::Draft => 33,
            Self::Fine => 65,
        }
    }
}

/// The colors of a print without grain, halation, and other effects, as a 3D
/// table from the light on the film to the encoded sRGB picture.
///
/// Exposure and white balance are not in the table: they belong to the
/// [`input_matrix`](crate::input_matrix). A clone shares the table.
#[derive(Clone, Debug)]
pub struct PreviewLut {
    points: usize,
    colors: Arc<[f32]>,
}

impl PreviewLut {
    /// ACEScct value of the first point of each axis: black. The engine has no
    /// result for negative light, so points below black would only add an error.
    pub const AXIS_START: f32 = 0.072_905_53;
    /// ACEScct value of the last point of each axis, 5.3 stops above mid-gray.
    /// A larger range gives a larger error.
    pub const AXIS_END: f32 = 0.72;

    /// Makes the table for the film, the paper, and the print light of
    /// `settings`.
    ///
    /// # Errors
    ///
    /// Returns an error if the film or the paper is unknown.
    pub fn new(settings: &PrintSettings, size: LutSize) -> Result<Self, PrintError> {
        let output = PrintOutput {
            color_space: OutputColorSpace::Srgb,
            effects: Effects::ColorsOnly,
            ..PrintOutput::default()
        };
        let points = size.points();
        let printer = match size {
            LutSize::Live => Printer::live(settings, &output)?,
            LutSize::Draft | LutSize::Fine => Printer::new(settings, &output)?,
        };
        let picture = printer.expose(grid(points)?)?;
        Ok(Self {
            points,
            colors: picture.into_data().into(),
        })
    }

    /// The table for the digital photo in sRGB, without a film and a paper. Its
    /// light comes from [`digital_matrix`](crate::digital_matrix).
    pub fn digital() -> Self {
        static DIGITAL: LazyLock<PreviewLut> = LazyLock::new(|| {
            let points = LutSize::Draft.points();
            let light = grid(points).expect("the size of the table is a valid image size");
            let white = PreviewLut::digital_white();
            let colors = light.map_pixels(|rgb| {
                rgb.map(|value| OutputColorSpace::Srgb.encode((value / white).min(1.0)))
            });
            PreviewLut {
                points,
                colors: colors.into_data().into(),
            }
        });
        DIGITAL.clone()
    }

    /// The light of sRGB white in [`PreviewLut::digital`]: the end of the axis.
    /// Thus the limit of the table is the limit of sRGB, and no cell contains
    /// the bend at white.
    pub(crate) fn digital_white() -> f32 {
        acescct_decode(Self::AXIS_END)
    }

    /// Points on each of the three axes.
    pub fn points(&self) -> usize {
        self.points
    }

    /// The encoded sRGB colors as interleaved RGB. Blue changes from one color
    /// to the next, then green, then red.
    pub fn colors(&self) -> &Arc<[f32]> {
        &self.colors
    }

    /// Prints `image` (linear camera RGB) and returns the encoded sRGB
    /// picture. `matrix` is the [`input_matrix`](crate::input_matrix).
    pub fn apply(&self, image: &LinearImage, matrix: &Matrix3) -> LinearImage {
        image.map_pixels(|camera| self.color(matrix.apply(camera)))
    }

    /// The color for `light`, with tetrahedral interpolation: a mix of 4
    /// points, on the way from the lowest to the highest corner of the cell.
    fn color(&self, light: [f32; CHANNELS]) -> [f32; CHANNELS] {
        let last = self.points - 1;
        let position = light.map(|value| {
            let offset = acescct_encode(value.max(0.0)) - Self::AXIS_START;
            (offset / (Self::AXIS_END - Self::AXIS_START)).clamp(0.0, 1.0) * last as f32
        });
        let cell = position.map(|value| (value as usize).min(last - 1));
        let strides = [self.points * self.points, self.points, 1];
        // The way goes along the axis with the largest fraction first.
        let mut steps: [(f32, usize); CHANNELS] =
            std::array::from_fn(|axis| (position[axis] - cell[axis] as f32, strides[axis]));
        steps.sort_unstable_by(|a, b| b.0.total_cmp(&a.0));

        let mut point = (0..CHANNELS).map(|axis| cell[axis] * strides[axis]).sum();
        let mut color = self.point(point);
        for (fraction, stride) in steps {
            let before = self.point(point);
            point += stride;
            let after = self.point(point);
            for channel in 0..CHANNELS {
                color[channel] += fraction * (after[channel] - before[channel]);
            }
        }
        color
    }

    fn point(&self, index: usize) -> [f32; CHANNELS] {
        let start = index * CHANNELS;
        [
            self.colors[start],
            self.colors[start + 1],
            self.colors[start + 2],
        ]
    }
}

/// The light at each point of the table, one pixel for each point.
fn grid(points: usize) -> Result<LinearImage, PrintError> {
    let step = (PreviewLut::AXIS_END - PreviewLut::AXIS_START) / (points - 1) as f32;
    let axis: Vec<f32> = (0..points)
        .map(|point| acescct_decode(PreviewLut::AXIS_START + point as f32 * step).max(0.0))
        .collect();
    let mut data = Vec::with_capacity(points.pow(3) * CHANNELS);
    for red in &axis {
        for green in &axis {
            for blue in &axis {
                data.extend([*red, *green, *blue]);
            }
        }
    }
    Ok(LinearImage::try_new(points * points, points, data)?)
}

/// What changes a LUT, and nothing else.
#[derive(Clone, Copy, Debug, PartialEq)]
struct LutKey {
    film: &'static str,
    /// `None` for a film that is already a positive.
    print: Option<PrintKey>,
    size: LutSize,
}

/// The paper and the light of the enlarger.
#[derive(Clone, Copy, Debug, PartialEq)]
struct PrintKey {
    paper: &'static str,
    exposure: f32,
    filter_magenta: f32,
    filter_yellow: f32,
}

impl LutKey {
    fn new(settings: &PrintSettings, size: LutSize) -> Result<Self, PrintError> {
        let (film, paper) = film_and_paper(settings)?;
        Ok(Self {
            film: film.id(),
            print: paper.map(|paper| PrintKey {
                paper: paper.id(),
                exposure: settings.print_exposure,
                filter_magenta: settings.filter_magenta,
                filter_yellow: settings.filter_yellow,
            }),
            size,
        })
    }
}

/// The LUTs of the last settings, so an undo or a second photo with the same
/// film needs no new LUT.
#[derive(Debug, Default)]
pub struct LutCache {
    /// The last used LUT is at the end.
    luts: Vec<(LutKey, PreviewLut)>,
}

impl LutCache {
    /// Gives the LUT for `settings`. It makes a new one only if the film, the
    /// paper, the print exposure, a filter, or the size is new.
    ///
    /// # Errors
    ///
    /// Returns an error if the film or the paper is unknown.
    pub fn lut(
        &mut self,
        settings: &PrintSettings,
        size: LutSize,
    ) -> Result<PreviewLut, PrintError> {
        let key = LutKey::new(settings, size)?;
        let known = self.luts.iter().position(|(other, _)| *other == key);
        let entry = match known {
            Some(index) => self.luts.remove(index),
            None => (key, PreviewLut::new(settings, size)?),
        };
        if self.luts.len() == CACHED_LUTS {
            self.luts.remove(0);
        }
        let lut = entry.1.clone();
        self.luts.push(entry);
        Ok(lut)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use inverso_core::color::{SRGB_TO_XYZ, srgb_decode};
    use inverso_core::test_utils::uniform_source;
    use rayon::prelude::*;

    use super::*;
    use crate::render::tests::{COLORS_ONLY, MID_GRAY, NEGATIVE, SLIDE, on_film};
    use crate::{digital_matrix, films, input_matrix};

    const RANDOM_COLORS: usize = 20_000;
    /// This part of the colors can have a larger error: a few very saturated
    /// blue colors, where the film changes faster than the table can follow.
    const EXCEPTIONS: usize = RANDOM_COLORS / 1000;
    /// The film with the largest errors, in dark blue.
    const TRI_X: &str = "kodak_trix";

    /// Errors of a LUT in levels of 255.
    #[derive(Debug)]
    struct LutError {
        mean: f32,
        /// Largest error without the [`EXCEPTIONS`].
        usual_max: f32,
        max: f32,
    }

    impl LutError {
        /// Compares the LUT with the engine for `light`.
        fn measure(film: &str, size: LutSize, light: &LinearImage) -> Self {
            let settings = on_film(film);
            let engine = Printer::new(&settings, &COLORS_ONLY).unwrap();
            let expected = engine.expose(light.clone()).unwrap();
            let actual = PreviewLut::new(&settings, size)
                .unwrap()
                .apply(light, &Matrix3::IDENTITY);

            let differences = actual.data().iter().zip(expected.data());
            let differences: Vec<f32> = differences.map(|(a, b)| (a - b).abs() * 255.0).collect();
            let (pixels, _) = differences.as_chunks::<CHANNELS>();
            let mut largest: Vec<f32> = pixels
                .iter()
                .map(|pixel| pixel.iter().copied().fold(0.0, f32::max))
                .collect();
            largest.sort_unstable_by(|a, b| b.total_cmp(a));
            Self {
                mean: differences.iter().sum::<f32>() / differences.len() as f32,
                usual_max: largest[EXCEPTIONS],
                max: largest[0],
            }
        }
    }

    /// Random sRGB colors at −3 to +3 stops, as light on the film.
    fn random_light() -> LinearImage {
        let mut random = uniform_source(1);
        let to_film = input_matrix(SRGB_TO_XYZ, &PrintSettings::default(), 0.0);
        let data = (0..RANDOM_COLORS)
            .flat_map(|_| {
                let color = [random(), random(), random()].map(srgb_decode);
                let gain = (random() * 6.0 - 3.0).exp2();
                to_film.apply(color.map(|value| value * gain))
            })
            .collect();
        LinearImage::try_new(RANDOM_COLORS, 1, data).unwrap()
    }

    /// Checks the errors of all films. `limits` gives the limits of the mean,
    /// the usual maximum, and the maximum for a film.
    fn check_all_films(size: LutSize, limits: impl Fn(&str) -> [f32; 3] + Sync) {
        let light = random_light();
        films().par_iter().for_each(|film| {
            let error = LutError::measure(film.id(), size, &light);
            println!("{size:?}, {}: {error:.2?}", film.id());
            let [mean, usual_max, max] = limits(film.id());
            assert!(
                error.mean < mean && error.usual_max < usual_max && error.max < max,
                "{}: {error:?}",
                film.id()
            );
        });
    }

    fn lut(settings: &PrintSettings) -> PreviewLut {
        PreviewLut::new(settings, LutSize::Draft).unwrap()
    }

    fn pixels(colors: &[[f32; 3]]) -> LinearImage {
        LinearImage::try_new(colors.len(), 1, colors.concat()).unwrap()
    }

    #[test]
    fn fine_lut_agrees_with_the_engine_for_each_film() {
        check_all_films(LutSize::Fine, |film| match film {
            TRI_X => [0.5, 7.0, 22.0],
            _ => [0.5, 4.0, 6.5],
        });
    }

    #[test]
    fn draft_and_live_luts_agree_with_the_engine_for_each_film() {
        for size in [LutSize::Draft, LutSize::Live] {
            check_all_films(size, |film| match film {
                TRI_X => [1.0, 24.0, 35.0],
                _ => [1.0, 12.0, 16.0],
            });
        }
    }

    #[test]
    fn the_digital_photo_keeps_its_srgb_colors() {
        let mut random = uniform_source(2);
        // Some values are brighter than white.
        let data = (0..3 * 1000).map(|_| random() * 1.2).collect();
        let photo = LinearImage::try_new(1000, 1, data).unwrap();
        let matrix = digital_matrix(SRGB_TO_XYZ, &PrintSettings::default(), 0.0);

        let shown = PreviewLut::digital().apply(&photo, &matrix);

        for (linear, shown) in photo.data().iter().zip(shown.data()) {
            let expected = OutputColorSpace::Srgb.encode(linear.min(1.0));
            let difference = (shown - expected).abs() * 255.0;
            assert!(difference < 0.5, "{linear}: {shown}, not {expected}");
        }
    }

    #[test]
    fn gray_stays_gray() {
        let grays = [0.0, MID_GRAY / 8.0, MID_GRAY, 1.0].map(|level| [level; 3]);
        for film in [NEGATIVE, SLIDE] {
            let picture = lut(&on_film(film)).apply(&pixels(&grays), &Matrix3::IDENTITY);
            let engine = Printer::new(&on_film(film), &COLORS_ONLY).unwrap();
            let expected = engine.expose(pixels(&grays)).unwrap();
            for (actual, expected) in picture.data().iter().zip(expected.data()) {
                assert!(
                    (actual - expected).abs() * 255.0 < 1.0,
                    "{film}: {picture:?}"
                );
            }
            let [red, green, blue] = picture.pixel(2, 0).unwrap();
            let cast = red.max(green).max(blue) - red.min(green).min(blue);
            assert!(cast * 255.0 < 3.0, "{film}: {picture:?}");
        }
    }

    #[test]
    fn light_outside_the_range_gives_the_color_of_the_nearest_point() {
        let lut = lut(&PrintSettings::default());
        let end = acescct_decode(PreviewLut::AXIS_END);
        let light = pixels(&[[end; 3], [1e6; 3], [0.0; 3], [-1.0; 3]]);

        let picture = lut.apply(&light, &Matrix3::IDENTITY);

        assert!(picture.data().iter().all(|value| value.is_finite()));
        let color = |x| picture.pixel(x, 0).unwrap();
        for (inside, outside) in [(0, 1), (2, 3)] {
            for (a, b) in color(inside).iter().zip(color(outside)) {
                assert!((a - b).abs() < 1e-3, "{picture:?}");
            }
        }
    }

    /// Whether `change` of the settings needs a new LUT.
    fn needs_new_lut(film: &str, change: impl Fn(&mut PrintSettings)) -> bool {
        let mut cache = LutCache::default();
        let mut settings = on_film(film);
        let before = cache.lut(&settings, LutSize::Draft).unwrap();
        change(&mut settings);
        let after = cache.lut(&settings, LutSize::Draft).unwrap();
        !Arc::ptr_eq(before.colors(), after.colors())
    }

    #[test]
    fn settings_outside_the_lut_give_the_same_lut() {
        let is_new = needs_new_lut(NEGATIVE, |settings| {
            settings.exposure = 1.0;
            settings.temperature = 0.5;
            settings.tint = -0.5;
            settings.grain = 0.0;
            settings.halation = 2.0;
            settings.paper = Some("kodak_portra_endura".into());
        });
        assert!(!is_new);
    }

    #[test]
    fn each_print_control_gives_a_new_lut() {
        let changes: [fn(&mut PrintSettings); 4] = [
            |settings| settings.print_exposure = 0.5,
            |settings| settings.filter_magenta = 1.0,
            |settings| settings.filter_yellow = 1.0,
            |settings| settings.paper = Some("kodak_supra_endura".into()),
        ];
        for (index, change) in changes.into_iter().enumerate() {
            assert!(needs_new_lut(NEGATIVE, change), "change {index}");
        }
    }

    #[test]
    fn print_controls_do_not_change_a_slide() {
        let print_controls = |settings: &mut PrintSettings| {
            settings.print_exposure = 1.0;
            settings.filter_magenta = 20.0;
            settings.filter_yellow = 20.0;
            settings.paper = Some("kodak_supra_endura".into());
        };
        let mut changed = on_film(SLIDE);
        print_controls(&mut changed);

        assert_eq!(lut(&changed).colors(), lut(&on_film(SLIDE)).colors());
        assert!(!needs_new_lut(SLIDE, print_controls));
    }

    #[test]
    fn the_cache_removes_the_lut_that_was_not_used_for_the_longest_time() {
        let mut cache = LutCache::default();
        let with_filter = |filter: usize| PrintSettings {
            filter_magenta: filter as f32,
            ..PrintSettings::default()
        };
        let mut use_filter = |filter| {
            let lut = cache.lut(&with_filter(filter), LutSize::Draft).unwrap();
            Arc::clone(lut.colors())
        };
        let first = use_filter(0);
        let second = use_filter(1);
        for filter in 2..CACHED_LUTS {
            use_filter(filter);
        }
        assert!(Arc::ptr_eq(&first, &use_filter(0)));
        use_filter(CACHED_LUTS);

        assert!(Arc::ptr_eq(&first, &use_filter(0)));
        assert!(!Arc::ptr_eq(&second, &use_filter(1)));
    }

    /// Run in release mode: `cargo test --release -p inverso-print
    /// time_of -- --ignored --nocapture`.
    #[test]
    #[ignore = "timing; run in release mode"]
    fn time_of_the_lut_and_of_a_proxy() {
        let (width, height) = (1600, 1067);
        let mut random = uniform_source(1);
        let data = (0..width * height * CHANNELS).map(|_| random()).collect();
        let proxy = LinearImage::try_new(width, height, data).unwrap();
        for size in [LutSize::Draft, LutSize::Fine] {
            for _ in 0..3 {
                let start = Instant::now();
                let lut = PreviewLut::new(&PrintSettings::default(), size).unwrap();
                let made = start.elapsed();
                let start = Instant::now();
                lut.apply(&proxy, &Matrix3::IDENTITY);
                println!("{size:?}: LUT {made:.1?}, proxy {:.1?}", start.elapsed());
            }
        }
    }
}
