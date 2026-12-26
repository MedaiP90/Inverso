//! Access to the simulation engine.

use inverso_core::image::LinearImage;
use inverso_film_engine::backend::cpu_backend::CpuBackend;
use inverso_film_engine::data_source::EmbeddedSource;
use inverso_film_engine::math::image::ImageBuf;
use inverso_film_engine::params::RuntimeParams;
use inverso_film_engine::pipeline::Pipeline;
use inverso_film_engine::profile::{Profile, load_profile_from};

use crate::{Film, Paper, PrintError};

/// The engine, ready to print photos on one film and paper.
pub(crate) struct Simulation(Pipeline);

impl Simulation {
    /// Prepares the film and the paper, or the film alone if `paper` is
    /// `None`. `params` must agree with the choice.
    pub(crate) fn new(
        film: &Film,
        paper: Option<&Paper>,
        params: RuntimeParams,
    ) -> Result<Self, PrintError> {
        // The engine always needs a print profile. For a scan, that is the film.
        let print_id = paper.map_or(film.id(), Paper::id);
        let (film, print) = (load_profile(film.id())?, load_profile(print_id)?);
        Pipeline::new_with_source(film, print, params, &EmbeddedSource)
            .map(Self)
            .map_err(engine_error)
    }

    /// Exposes `image` and returns the finished picture in linear light.
    pub(crate) fn run(&self, image: LinearImage) -> Result<LinearImage, PrintError> {
        with_engine_image(image, |input| self.0.process(input, &CpuBackend))
    }
}

fn load_profile(stock: &str) -> Result<Profile, PrintError> {
    load_profile_from(&EmbeddedSource, stock).map_err(engine_error)
}

fn engine_error(error: inverso_film_engine::Error) -> PrintError {
    PrintError::Engine(Box::new(error))
}

/// Runs `process` on `image` in the image type of the engine, and converts the
/// result back. Both types have the same layout, so no pixel is copied.
fn with_engine_image(
    image: LinearImage,
    process: impl FnOnce(ImageBuf) -> ImageBuf,
) -> Result<LinearImage, PrintError> {
    let output = process(engine_image(image)?);
    let output = LinearImage::try_new(output.width as usize, output.height as usize, output.data)?;
    Ok(output)
}

/// Moves the pixels of `image` to the image type of the engine.
pub(crate) fn engine_image(image: LinearImage) -> Result<ImageBuf, PrintError> {
    let (width, height) = (image.width(), image.height());
    let (Ok(engine_width), Ok(engine_height)) = (u32::try_from(width), u32::try_from(height))
    else {
        return Err(PrintError::ImageTooLarge { width, height });
    };
    Ok(ImageBuf::from_data(
        engine_width,
        engine_height,
        image.into_data(),
    ))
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
}
