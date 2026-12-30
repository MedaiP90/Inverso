//! The parameters of the simulation engine. No other code sets them.

use inverso_core::{OutputColorSpace, PrintSettings};
use inverso_film_engine::params::RuntimeParams;

use crate::{Effects, OutputPath, PrintError, PrintOutput};

/// Points per side of the tables that replace the spectral calculation of
/// the enlarger and the scanner for each pixel.
const TABLE_POINTS: u32 = 33;
/// Points per side of these tables for a preview that follows a control. The
/// largest error is 1.8 of 255, and the tables need much less time.
const LIVE_TABLE_POINTS: u32 = 9;

/// How the blurs that the engine measures in pixels follow the size of the
/// photo. With 1.0, a blur much narrower than a pixel would do nothing, but a
/// full print that is made smaller keeps a part of it. This value gives the
/// noise of such a print.
const PIXEL_BLUR_EXPONENT: f32 = 0.35;

/// Makes the engine parameters for a film with the output path `path`.
///
/// The exposure and the white balance of `settings` are not here: they change
/// the photo before the film.
pub(crate) fn runtime_params(
    settings: &PrintSettings,
    path: OutputPath,
    output: &PrintOutput,
) -> Result<RuntimeParams, PrintError> {
    let mut params = RuntimeParams::default();
    params.io.scan_film = path == OutputPath::DirectScan;
    params.io.output_color_space = engine_color_space(output.color_space)?.into();
    // The engine has only the sRGB curve, so the caller encodes the image.
    params.io.output_cctf_encoding = false;
    params.camera.film_format_mm = output.film_long_side_mm;
    // A higher factor of the engine makes the print darker, as in a darkroom.
    params.enlarger.print_exposure = (-settings.print_exposure).exp2();
    // The engine has the filters of an enlarger: on a negative print, more
    // filter gives the opposite color.
    params.enlarger.m_filter_shift = -settings.filter_magenta;
    params.enlarger.y_filter_shift = -settings.filter_yellow;
    params.settings.use_enlarger_lut = true;
    params.settings.use_scanner_lut = true;
    params.settings.lut_resolution = TABLE_POINTS;
    match output.effects {
        Effects::All if settings.effects => {
            set_effect_amounts(&mut params, settings);
            scale_pixel_effects(&mut params, output.photo_scale);
        }
        Effects::All | Effects::ColorsOnly => remove_effects(&mut params),
    }
    Ok(params)
}

/// `params` with small tables, for a preview that follows a control.
pub(crate) fn with_live_tables(mut params: RuntimeParams) -> RuntimeParams {
    params.settings.lut_resolution = LIVE_TABLE_POINTS;
    params
}

fn engine_color_space(space: OutputColorSpace) -> Result<&'static str, PrintError> {
    match space {
        OutputColorSpace::Srgb => Ok("sRGB"),
        OutputColorSpace::DisplayP3 => Ok("Display P3"),
        OutputColorSpace::AdobeRgb => Ok("Adobe RGB (1998)"),
        OutputColorSpace::ProPhoto => Err(PrintError::UnsupportedColorSpace),
    }
}

fn set_effect_amounts(params: &mut RuntimeParams, settings: &PrintSettings) {
    let grain_amount = f64::from(settings.grain);
    let grain = &mut params.film_render.grain;
    grain.active = grain_amount > 0.0;
    // The noise is proportional to the square root of the particle area.
    grain.agx_particle_area_um2 *= grain_amount * grain_amount;

    let halation_amount = f64::from(settings.halation);
    let halation = &mut params.film_render.halation;
    halation.active = halation_amount > 0.0;
    halation.halation_amount = halation_amount;
    // The scatter is a mix: more than 1 sharpens the image.
    halation.scatter_amount = halation_amount.min(1.0);
}

/// Changes the effects that the engine measures in pixels for a photo that was
/// made smaller by `scale`. All other effects have a size on the film.
fn scale_pixel_effects(params: &mut RuntimeParams, scale: f32) {
    let factor = scale.powf(PIXEL_BLUR_EXPONENT);
    params.film_render.grain.blur *= factor;
    params.print_render.glare.blur *= factor;
    let [sharpening_sigma, _] = &mut params.scanner.unsharp_mask;
    *sharpening_sigma *= factor;
}

/// Turns off each effect that makes a pixel depend on its neighbors or on noise.
fn remove_effects(params: &mut RuntimeParams) {
    params.film_render.grain.active = false;
    params.film_render.halation.active = false;
    params.film_render.dir_couplers.diffusion_size_um = 0.0;
    params.print_render.glare.active = false;
    params.scanner.unsharp_mask = [0.0, 0.0];
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params(settings: &PrintSettings) -> RuntimeParams {
        runtime_params(settings, OutputPath::DirectScan, &PrintOutput::default()).unwrap()
    }

    #[test]
    fn default_amounts_keep_the_effects_of_the_engine() {
        let ours = params(&PrintSettings::default()).film_render;
        let engine = RuntimeParams::default().film_render;

        assert!(ours.grain.active && ours.halation.active);
        assert_eq!(
            ours.grain.agx_particle_area_um2,
            engine.grain.agx_particle_area_um2
        );
        assert_eq!(
            ours.halation.halation_amount,
            engine.halation.halation_amount
        );
        assert_eq!(ours.halation.scatter_amount, engine.halation.scatter_amount);
    }

    #[test]
    fn strong_halation_does_not_raise_the_scatter() {
        let halation = params(&PrintSettings {
            halation: 2.0,
            ..PrintSettings::default()
        })
        .film_render
        .halation;

        assert_eq!(
            (halation.halation_amount, halation.scatter_amount),
            (2.0, 1.0)
        );
    }

    #[test]
    fn settings_without_effects_print_only_the_colors() {
        let settings = PrintSettings {
            effects: false,
            ..PrintSettings::default()
        };
        let colors_only = PrintOutput {
            effects: Effects::ColorsOnly,
            ..PrintOutput::default()
        };
        let expected = runtime_params(&settings, OutputPath::DirectScan, &colors_only).unwrap();

        assert_eq!(format!("{:?}", params(&settings)), format!("{expected:?}"));
    }

    #[test]
    fn amounts_of_zero_turn_the_effects_off() {
        let film = params(&PrintSettings {
            grain: 0.0,
            halation: 0.0,
            ..PrintSettings::default()
        })
        .film_render;

        assert!(!film.grain.active && !film.halation.active);
    }
}
