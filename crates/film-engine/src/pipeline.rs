//! 3-stage simulation pipeline: Filming → Printing → Scanning.
//!
//! Full calibration chain:
//!   1. Load spectra LUT → compute TC LUT for film sensitivity
//!   2. Process virtual gray card through filming to get midgray spectral density
//!   3. Compute print exposure normalization factor from midgray spectral density
//!   4. Pass all calibration data to the pipeline stages

mod resident;

use crate::backend::ComputeBackend;
use crate::math::colorspace::{ColorSpace, find_color_space};
use crate::math::image::ImageBuf;
use crate::math::spectral::{Illuminant, TcLut, find_illuminant};

use crate::Error;
use crate::data_source::DataSource;
use crate::enlarger;
use crate::params::RuntimeParams;
use crate::profile::Profile;
use crate::spectral_service;
use crate::stages;

fn apply_film_specific_params(film: &Profile, params: &mut RuntimeParams) {
    if film.is_positive() {
        params.film_render.dir_couplers.gamma_samelayer_rgb = [0.12, 0.08, 0.06];
        params.film_render.dir_couplers.gamma_interlayer_r_to_gb = [0.12, 0.06];
        params.film_render.dir_couplers.gamma_interlayer_g_to_rb = [0.08, 0.06];
        params.film_render.dir_couplers.gamma_interlayer_b_to_rg = [0.06, 0.06];

        // The Python reference sets different coupler values for these two
        // films in `_apply_film_specifics`. All other slide films keep the
        // general values above.
        let dir = &mut params.film_render.dir_couplers;
        match film.info.stock.as_deref() {
            Some("fujifilm_velvia_100") => {
                dir.gamma_samelayer_rgb = [0.108, 0.072, 0.054];
                dir.gamma_interlayer_r_to_gb = [0.108, 0.054];
                dir.gamma_interlayer_g_to_rb = [0.072, 0.054];
                dir.gamma_interlayer_b_to_rg = [0.054, 0.054];
            }
            Some("fujifilm_provia_100f") => {
                dir.gamma_samelayer_rgb = [0.156, 0.104, 0.078];
                dir.gamma_interlayer_r_to_gb = [0.156, 0.078];
                dir.gamma_interlayer_g_to_rb = [0.104, 0.078];
                dir.gamma_interlayer_b_to_rg = [0.078, 0.078];
            }
            _ => {}
        }
    } else if film.is_negative() {
        params.film_render.dir_couplers.gamma_samelayer_rgb = [0.336, 0.319, 0.273];
        params.film_render.dir_couplers.gamma_interlayer_r_to_gb = [0.353, 0.302];
        params.film_render.dir_couplers.gamma_interlayer_g_to_rb = [0.154, 0.353];
        params.film_render.dir_couplers.gamma_interlayer_b_to_rg = [0.168, 0.226];
    }

    // Monochrome grain is derived from the film, never user-set — clear it
    // for colour so a stray params file can't correlate the colour channels'
    // noise.
    params.film_render.grain.monochrome = film.is_bw();
    if film.is_bw() {
        // Upstream n_channels==1 semantics (`match_channels` keeps channel 0
        // of every per-channel tuple; the DIR matrix is 1×1 self-inhibition
        // with no interlayer terms). Forcing the arrays to channel-0 keeps the
        // broadcast 3-channel engine numerically identical to the upstream
        // single-channel run.
        let dir = &mut params.film_render.dir_couplers;
        dir.gamma_samelayer_rgb = [dir.gamma_samelayer_rgb[0]; 3];
        dir.gamma_interlayer_r_to_gb = [0.0, 0.0];
        dir.gamma_interlayer_g_to_rb = [0.0, 0.0];
        dir.gamma_interlayer_b_to_rg = [0.0, 0.0];
        let g = &mut params.film_render.grain;
        g.agx_particle_scale = [g.agx_particle_scale[0]; 3];
        g.density_min = [g.density_min[0]; 3];
        g.uniformity = [g.uniformity[0]; 3];
        let h = &mut params.film_render.halation;
        h.halation_strength = [h.halation_strength[0]; 3];
        h.scatter_core_um = [h.scatter_core_um[0]; 3];
        h.scatter_tail_um = [h.scatter_tail_um[0]; 3];
        h.scatter_tail_weight = [h.scatter_tail_weight[0]; 3];
        h.halation_first_sigma_um = [h.halation_first_sigma_um[0]; 3];
    }
}

/// The profile that the scanner reads.
fn scanned_profile<'a>(
    film: &'a Profile,
    print: &'a Profile,
    params: &RuntimeParams,
) -> &'a Profile {
    if params.io.scan_film { film } else { print }
}

/// Find the viewing light source of the profile that the scanner reads.
fn find_viewing_illuminant(
    film: &Profile,
    print: &Profile,
    params: &RuntimeParams,
) -> Result<Illuminant, Error> {
    let name = &scanned_profile(film, print, params).info.viewing_illuminant;
    Ok(find_illuminant(name)?)
}

/// Set the neutral filters of the enlarger from the database, and return them.
///
/// The filters in `params` stay when the database does not have the combination.
/// `params` holds f32. The returned values keep the f64 precision of the
/// database, because f32 costs about 4e-8 in the filtered light.
fn resolve_neutral_filters(
    film: &Profile,
    print: &Profile,
    params: &mut RuntimeParams,
    source: &dyn DataSource,
) -> [f64; 3] {
    let enlarger = &mut params.enlarger;
    let database = crate::neutral_filters::NeutralFilters::load_from(source);
    let print_stock = print.info.stock.as_deref().unwrap_or("");
    let film_stock = film.info.stock.as_deref().unwrap_or("");
    if let Some([c, m, y]) = database.lookup(print_stock, &enlarger.illuminant, film_stock) {
        enlarger.c_filter_neutral = c as f32;
        enlarger.m_filter_neutral = m as f32;
        enlarger.y_filter_neutral = y as f32;
        return [c, m, y];
    }
    [
        enlarger.c_filter_neutral as f64,
        enlarger.m_filter_neutral as f64,
        enlarger.y_filter_neutral as f64,
    ]
}

/// Build the Hanatos2025 table for the film.
///
/// The table is not normalized, because the profile sensitivities already give
/// about 1.0 for mid-gray. It includes the input gamut compression, so the code
/// for each pixel does not need it.
fn load_hanatos_tc_lut(
    film: &Profile,
    params: &RuntimeParams,
    reference_illuminant: Illuminant,
    source: &dyn DataSource,
) -> Result<TcLut, Error> {
    let spectra_lut = spectral_service::load_spectra_lut_from(source)?;
    let sensitivity = film.sensitivity_f64();
    let window_params = &film.data.hanatos2025_adaptation_window_params;
    let tc_lut = if window_params.len() >= 4 {
        spectral_service::compute_tc_lut_with_window(
            &spectra_lut,
            &sensitivity,
            window_params,
            reference_illuminant.spd_f64,
        )
    } else {
        spectral_service::compute_tc_lut(&spectra_lut, &sensitivity)
    };
    crate::input_gamut::compress_tc_lut(
        &tc_lut,
        &params.io.input_gamut_compress,
        reference_illuminant.spd,
    )
}

/// Calculate the factor that gives a gray card the correct print exposure.
///
/// Mirrors the Python `_compute_exposure_factor_midgray`.
fn calibrate_print_exposure(
    tc_lut: &TcLut,
    front_illuminant: Illuminant,
    film: &Profile,
    print_sensitivity: &[[f64; 3]],
    print_illuminant: &[f64],
    params: &RuntimeParams,
) -> f64 {
    let raw = enlarger::midgray_raw_hanatos(tc_lut, front_illuminant.spd);
    let density_spectral = enlarger::midgray_density_spectral_from_raw(raw, film, params);
    enlarger::compute_exposure_factor(&density_spectral, print_illuminant, print_sensitivity)
}

#[derive(Clone)]
pub struct Pipeline {
    film: Profile,
    print: Profile,
    params: RuntimeParams,
    tc_lut: TcLut,
    /// Reference light source of the film, for the RGB→tc projection before the
    /// TC LUT lookup.
    front_illuminant: Illuminant,
    /// Viewing light source of the profile that the scanner reads.
    viewing_illuminant: Illuminant,
    input_color_space: ColorSpace,
    output_color_space: ColorSpace,
    /// Print exposure normalization factor (1/geomean of midgray raw through enlarger).
    print_exposure_factor: f64,
    /// Filtered enlarger illuminant for printing stage (f64 for Python parity).
    print_illuminant: Vec<f64>,
    /// Output gamut compressor (built once).
    output_gamut: crate::gamut_compression::OutputGamutCompress,
}

impl Pipeline {
    /// Create pipeline with full Hanatos2025 spectral upsampling and calibration.
    ///
    /// # Errors
    ///
    /// Returns an error if the name of a light source or of a color space
    /// is unknown, or if the spectral data cannot be loaded.
    pub fn new_with_source(
        film: Profile,
        print: Profile,
        mut params: RuntimeParams,
        source: &dyn DataSource,
    ) -> Result<Self, Error> {
        // B&W profiles: collapse the development-time family to its middle
        // time and broadcast the single channel onto the 3-channel engine
        // layout. Must happen before anything reads the profile data.
        let film = crate::profile::resolve_for_render(film);
        let print = crate::profile::resolve_for_render(print);

        // Python parity: mirror `_apply_film_specifics` in
        // `spektrafilm/runtime/params_builder.py`. Python applies these
        // overrides inside `digest_params()` before the pipeline runs,
        // so a fresh `RuntimeParams::default()` does NOT match what
        // Python uses. The DIR-coupler gammas in particular differ
        // between positive and negative films.
        apply_film_specific_params(&film, &mut params);

        let neutral_cmy = resolve_neutral_filters(&film, &print, &mut params, source);
        let viewing_illuminant = find_viewing_illuminant(&film, &print, &params)?;
        let input_color_space = find_color_space(&params.io.input_color_space)?;
        let output_color_space = find_color_space(&params.io.output_color_space)?;

        let front_illuminant = find_illuminant(&film.info.reference_illuminant)?;
        let tc_lut = load_hanatos_tc_lut(&film, &params, front_illuminant, source)?;
        let print_sensitivity = print.sensitivity_f64();
        let [c_neutral, m_neutral, y_neutral] = neutral_cmy;
        let print_illuminant = enlarger::enlarger_filtered_illuminant_f64(
            &params.enlarger.illuminant,
            c_neutral,
            m_neutral + params.enlarger.m_filter_shift as f64,
            y_neutral + params.enlarger.y_filter_shift as f64,
        )?;
        let print_exposure_factor = calibrate_print_exposure(
            &tc_lut,
            front_illuminant,
            &film,
            &print_sensitivity,
            &print_illuminant,
            &params,
        );

        tracing::info!(
            lut_size = tc_lut.size,
            film = film.info.stock.as_deref().unwrap_or("unknown"),
            print_exposure_factor = print_exposure_factor,
            "pipeline calibrated"
        );

        let output_gamut = crate::gamut_compression::OutputGamutCompress::build(
            &params.io.output_gamut_compress,
            output_color_space,
        );
        Ok(Self {
            film,
            print,
            params,
            tc_lut,
            front_illuminant,
            viewing_illuminant,
            input_color_space,
            output_color_space,
            print_exposure_factor,
            print_illuminant,
            output_gamut,
        })
    }

    /// Scan the developed film or print.
    fn scan(&self, density_cmy: &ImageBuf, backend: &dyn ComputeBackend) -> ImageBuf {
        let inputs = stages::scanning::ScanInputs {
            profile: scanned_profile(&self.film, &self.print, &self.params),
            params: &self.params,
            gamut: &self.output_gamut,
            illuminant: self.viewing_illuminant.spd_f64,
            output_color_space: self.output_color_space,
        };
        stages::scanning::scan(density_cmy, &inputs, backend)
    }

    pub fn process(&self, image: ImageBuf, backend: &dyn ComputeBackend) -> ImageBuf {
        tracing::info!(backend = backend.name(), "pipeline: start");

        // GPU fast path: dispatch the whole filming→printing→scanning chain
        // (or filming→scanning when scan_film) as a single GPU command
        // buffer — one upload + one readback total. The shaders run the
        // extended resident chain, including camera/scanner lens blur
        // and highlight boost. Backends that do not
        // implement the resident chain return `None` and fall through.
        if let Some(out) = self.try_gpu_resident(&image, backend) {
            tracing::info!("pipeline: gpu-resident fast path complete");
            if backend.resident_chain_applies_post_scan() {
                return out;
            }
            return self.apply_post_scan(out);
        }

        let log_raw = stages::filming::expose(
            &image,
            &stages::filming::ExposeInputs {
                params: &self.params,
                tc_lut: &self.tc_lut,
                front_illuminant: self.front_illuminant.spd,
                input_color_space: self.input_color_space,
            },
            backend,
        );
        let filmed = stages::filming::develop(&log_raw, &self.film, &self.params, backend);
        tracing::info!("pipeline: filming complete");

        if self.params.io.scan_film {
            let result = self.scan(&filmed, backend);
            tracing::info!("pipeline: scanning complete (film scan)");
            result
        } else {
            let printed = stages::printing::process_with_calibration(
                &filmed,
                &stages::printing::PrintInputs {
                    film: &self.film,
                    print: &self.print,
                    params: &self.params,
                    print_illuminant: &self.print_illuminant,
                    exposure_factor: self.print_exposure_factor,
                },
                backend,
            );
            tracing::info!("pipeline: printing complete");
            let result = self.scan(&printed, backend);
            tracing::info!("pipeline: scanning complete");
            result
        }
    }

    /// After the GPU fast path returns linear RGB, apply sRGB encoding + clip
    /// (the only post-scan op when no scanner blur/unsharp/glare is active).
    fn apply_post_scan(&self, mut rgb: ImageBuf) -> ImageBuf {
        use rayon::prelude::*;
        let zero = 0.0;
        let one = 1.0;
        if self.params.io.output_cctf_encoding {
            rgb.data.par_iter_mut().for_each(|v| {
                *v = crate::math::srgb::srgb_encode((*v).clamp(zero, one));
            });
        } else {
            rgb.data
                .par_iter_mut()
                .for_each(|v| *v = (*v).clamp(zero, one));
        }
        rgb
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data_source::EmbeddedSource;
    use crate::math::Error as MathError;
    use crate::profile::load_profile_from;

    type CouplerGammas = ([f64; 3], [f64; 2], [f64; 2], [f64; 2]);

    /// Coupler values of each slide film: same layer, R to GB, G to RB, B to RG.
    /// The values come from `_apply_film_specifics` in the Python reference.
    const GENERAL_SLIDE: CouplerGammas =
        ([0.12, 0.08, 0.06], [0.12, 0.06], [0.08, 0.06], [0.06, 0.06]);
    const SLIDE_FILMS: [(&str, CouplerGammas); 4] = [
        (
            "fujifilm_provia_100f",
            (
                [0.156, 0.104, 0.078],
                [0.156, 0.078],
                [0.104, 0.078],
                [0.078, 0.078],
            ),
        ),
        (
            "fujifilm_velvia_100",
            (
                [0.108, 0.072, 0.054],
                [0.108, 0.054],
                [0.072, 0.054],
                [0.054, 0.054],
            ),
        ),
        ("kodak_ektachrome_100", GENERAL_SLIDE),
        ("kodak_kodachrome_64", GENERAL_SLIDE),
    ];

    #[test]
    fn slide_films_use_python_coupler_values() {
        for (stock, expected) in SLIDE_FILMS {
            let film = load_profile_from(&EmbeddedSource, stock).unwrap();
            let mut params = RuntimeParams::default();

            apply_film_specific_params(&film, &mut params);

            let dir = &params.film_render.dir_couplers;
            let actual = (
                dir.gamma_samelayer_rgb,
                dir.gamma_interlayer_r_to_gb,
                dir.gamma_interlayer_g_to_rb,
                dir.gamma_interlayer_b_to_rg,
            );
            assert_eq!(actual, expected, "wrong coupler values for {stock}");
        }
    }
    fn all_profiles() -> Vec<Profile> {
        let stocks = EmbeddedSource.profile_stocks().unwrap();
        assert!(!stocks.is_empty(), "no profiles found");
        stocks
            .iter()
            .map(|stock| load_profile_from(&EmbeddedSource, stock).unwrap())
            .collect()
    }

    #[test]
    fn all_profile_light_sources_are_known() {
        for profile in all_profiles() {
            let info = &profile.info;
            find_illuminant(&info.viewing_illuminant).unwrap();
            if profile.is_filming() {
                find_illuminant(&info.reference_illuminant).unwrap();
            } else {
                enlarger::find_enlarger_illuminant(&info.reference_illuminant).unwrap();
            }
        }
    }

    const UNKNOWN_NAME: &str = "candle";

    fn portra_and_endura() -> (Profile, Profile) {
        let load = |stock| load_profile_from(&EmbeddedSource, stock).unwrap();
        (load("kodak_portra_400"), load("kodak_portra_endura"))
    }

    fn build_error(film: Profile, print: Profile, params: RuntimeParams) -> Error {
        let result = Pipeline::new_with_source(film, print, params, &EmbeddedSource);
        result.err().expect("the name is unknown")
    }

    fn assert_unknown_light_source(error: Error) {
        assert!(
            matches!(&error, Error::Math(MathError::UnknownIlluminant { name }) if name == UNKNOWN_NAME),
            "{error}"
        );
    }

    fn assert_unknown_color_space(error: Error) {
        assert!(
            matches!(&error, Error::Math(MathError::UnknownColorSpace { name }) if name == UNKNOWN_NAME),
            "{error}"
        );
    }

    #[test]
    fn constructor_rejects_unknown_film_light_source() {
        let (mut film, print) = portra_and_endura();
        film.info.reference_illuminant = UNKNOWN_NAME.into();
        assert_unknown_light_source(build_error(film, print, RuntimeParams::default()));
    }

    #[test]
    fn constructor_rejects_unknown_viewing_light_source() {
        let (film, mut print) = portra_and_endura();
        print.info.viewing_illuminant = UNKNOWN_NAME.into();
        assert_unknown_light_source(build_error(film, print, RuntimeParams::default()));
    }

    #[test]
    fn constructor_rejects_unknown_enlarger_light_source() {
        let (film, print) = portra_and_endura();
        let mut params = RuntimeParams::default();
        params.enlarger.illuminant = UNKNOWN_NAME.into();
        assert_unknown_light_source(build_error(film, print, params));
    }

    #[test]
    fn constructor_rejects_unknown_input_color_space() {
        let (film, print) = portra_and_endura();
        let mut params = RuntimeParams::default();
        params.io.input_color_space = UNKNOWN_NAME.into();
        assert_unknown_color_space(build_error(film, print, params));
    }

    #[test]
    fn constructor_rejects_unknown_output_color_space() {
        let (film, print) = portra_and_endura();
        let mut params = RuntimeParams::default();
        params.io.output_color_space = UNKNOWN_NAME.into();
        assert_unknown_color_space(build_error(film, print, params));
    }

    /// Render a mid-gray pixel on the default path of the film, as 8-bit levels.
    /// All output spaces use the sRGB curve here, only to measure the gray in levels.
    fn render_mid_gray(film: Profile, output_color_space: &str) -> [f64; 3] {
        let mut params = RuntimeParams::default();
        params.io.output_color_space = output_color_space.into();
        params.io.scan_film = film.info.target_print.is_none();
        params.film_render.grain.active = false;
        params.film_render.halation.active = false;
        params.print_render.glare.active = false;
        let print = match &film.info.target_print {
            Some(stock) => load_profile_from(&EmbeddedSource, stock).unwrap(),
            None => film.clone(),
        };
        let mid_gray = 0.18;
        let image = ImageBuf::from_data(1, 1, vec![mid_gray; 3]);

        let output = Pipeline::new_with_source(film, print, params, &EmbeddedSource)
            .unwrap()
            .process(image, &crate::backend::cpu_backend::CpuBackend);

        output.get(0, 0).map(|value| value as f64 * 255.0)
    }

    /// Largest difference between the channels of a printed gray, in 8-bit levels.
    /// Python gives (115, 116, 116) for the tungsten films. Rounded values that
    /// differ by 1 come from values that differ by less than 2.
    const PRINT_GRAY_TOLERANCE: f64 = 2.0;
    /// Slide films have no print step that balances the gray, so the film keeps
    /// its own small color cast. The largest is about 5 levels (Kodachrome 64).
    /// The port agrees with Python for the slide films, so this is not a defect.
    const SLIDE_GRAY_TOLERANCE: f64 = 6.0;

    #[test]
    fn mid_gray_stays_neutral_on_each_color_film() {
        for film in all_profiles() {
            if !(film.is_filming() && film.is_color()) {
                continue;
            }
            let stock = film.info.stock.clone().unwrap();
            let tolerance = if film.is_positive() {
                SLIDE_GRAY_TOLERANCE
            } else {
                PRINT_GRAY_TOLERANCE
            };

            let levels = render_mid_gray(film, "sRGB");

            println!("{stock}: {levels:.2?}");
            let highest = levels.into_iter().fold(f64::MIN, f64::max);
            let lowest = levels.into_iter().fold(f64::MAX, f64::min);
            assert!(
                highest - lowest < tolerance,
                "{stock} must keep a neutral gray, but gives {levels:.2?}"
            );
        }
    }

    #[test]
    fn mid_gray_stays_neutral_in_each_output_space() {
        for output_color_space in ["sRGB", "Display P3", "Adobe RGB (1998)"] {
            let (film, _) = portra_and_endura();

            let levels = render_mid_gray(film, output_color_space);

            let highest = levels.into_iter().fold(f64::MIN, f64::max);
            let lowest = levels.into_iter().fold(f64::MAX, f64::min);
            assert!(
                highest - lowest < PRINT_GRAY_TOLERANCE,
                "{output_color_space} must keep a neutral gray, but gives {levels:.2?}"
            );
        }
    }
}
