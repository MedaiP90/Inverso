//! Access to the simulation engine.

use inverso_core::image::LinearImage;
use spektrafilm_core::data_source::EmbeddedSource;
use spektrafilm_core::params::RuntimeParams;
use spektrafilm_core::pipeline::Pipeline;
use spektrafilm_core::profile::{Profile, load_profile_from};
use spektrafilm_gpu::cpu_backend::CpuBackend;
use spektrafilm_math::image::ImageBuf;

use crate::{Film, Paper, PrintError};

/// Exposes `image` on the film and prints it on the paper, or scans the film
/// if there is no paper.
pub(crate) fn render(
    film: &Film,
    paper: Option<&Paper>,
    mut params: RuntimeParams,
    image: LinearImage,
) -> Result<LinearImage, PrintError> {
    params.io.scan_film = paper.is_none();
    // The engine always needs a print profile. For a scan, that is the film.
    let print_id = paper.map_or(film.id(), Paper::id);
    let (film, print) = (load_profile(film.id())?, load_profile(print_id)?);
    let pipeline = Pipeline::new_with_source(film, print, params, &EmbeddedSource)
        .map_err(PrintError::Engine)?;
    with_engine_image(image, |input| pipeline.process(input, &CpuBackend))
}

fn load_profile(stock: &str) -> Result<Profile, PrintError> {
    load_profile_from(&EmbeddedSource, stock).map_err(|error| PrintError::Engine(error.to_string()))
}

/// Runs `process` on `image` in the image type of the engine, and converts the
/// result back. Both types have the same layout, so no pixel is copied.
fn with_engine_image(
    image: LinearImage,
    process: impl FnOnce(ImageBuf) -> ImageBuf,
) -> Result<LinearImage, PrintError> {
    let (width, height) = (image.width(), image.height());
    let (Ok(engine_width), Ok(engine_height)) = (u32::try_from(width), u32::try_from(height))
    else {
        return Err(PrintError::ImageTooLarge { width, height });
    };
    let output = process(ImageBuf::from_data(
        engine_width,
        engine_height,
        image.into_data(),
    ));
    let output = LinearImage::try_new(output.width as usize, output.height as usize, output.data)?;
    Ok(output)
}

/// Linear value of mid-gray in the engine.
#[cfg(test)]
pub(crate) const MID_GRAY: f32 = 0.184;

/// Parameters without exposure correction, and without each effect that makes
/// a pixel depend on its neighbors or on noise.
#[cfg(test)]
pub(crate) fn colors_only() -> RuntimeParams {
    let mut params = RuntimeParams::default();
    params.camera.auto_exposure = false;
    params.film_render.grain.active = false;
    params.film_render.halation.active = false;
    params.film_render.dir_couplers.diffusion_size_um = 0.0;
    params.print_render.glare.active = false;
    params.scanner.unsharp_mask = [0.0, 0.0];
    params
}

/// Makes an image with one row, and one gray pixel for each level.
#[cfg(test)]
pub(crate) fn gray_row(levels: &[f32]) -> LinearImage {
    let data = levels.iter().flat_map(|level| [*level; 3]).collect();
    LinearImage::try_new(levels.len(), 1, data).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conversion_keeps_the_size_and_the_pixels() {
        let data: Vec<f32> = (0..3 * 2 * 3).map(|value| value as f32).collect();
        let image = LinearImage::try_new(3, 2, data).unwrap();

        let output = with_engine_image(image.clone(), |input| input).unwrap();

        assert_eq!(output, image);
    }

    #[test]
    fn portra_400_on_portra_endura_gives_finite_values() {
        let gray = LinearImage::try_new(8, 8, vec![MID_GRAY; 8 * 8 * 3]).unwrap();

        let film = Film::by_id("kodak_portra_400").unwrap();
        let paper = Paper::by_id("kodak_portra_endura").unwrap();

        let print = render(film, Some(paper), RuntimeParams::default(), gray).unwrap();

        assert_eq!((print.width(), print.height()), (8, 8));
        assert!(print.data().iter().all(|value| value.is_finite()));
    }
}
