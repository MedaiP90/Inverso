//! Access to the simulation engine.

use std::sync::atomic::{AtomicBool, Ordering};

use inverso_core::image::LinearImage;
use inverso_film_engine::data_source::EmbeddedSource;
use inverso_film_engine::film_chain::{FilmChain, FilmChainError};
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
        linear_image(self.0.process(engine_image(image)?))
    }

    /// The same as [`Simulation::run`], but on `chain`. If `chain` gives no
    /// picture, the CPU uses the same input, and the error is in the result. After
    /// a cancel, the CPU does not start.
    pub(crate) fn run_on(
        &self,
        chain: &dyn FilmChain,
        image: LinearImage,
        cancel: &AtomicBool,
    ) -> Result<(LinearImage, Option<FilmChainError>), PrintError> {
        let input = engine_image(image)?;
        let (output, error) = match self.0.process_with(&input, chain, cancel) {
            Ok(output) => (output, None),
            Err(FilmChainError::Cancelled) => return Err(PrintError::Cancelled),
            Err(_) if cancel.load(Ordering::Relaxed) => return Err(PrintError::Cancelled),
            Err(error) => (self.0.process(input), Some(error)),
        };
        Ok((linear_image(output)?, error))
    }
}

fn load_profile(stock: &str) -> Result<Profile, PrintError> {
    load_profile_from(&EmbeddedSource, stock).map_err(engine_error)
}

fn engine_error(error: inverso_film_engine::Error) -> PrintError {
    PrintError::Engine(Box::new(error))
}

/// Moves the pixels of `image` from the image type of the engine.
fn linear_image(image: ImageBuf) -> Result<LinearImage, PrintError> {
    let (width, height) = (image.width as usize, image.height as usize);
    Ok(LinearImage::try_new(width, height, image.data)?)
}

/// Moves the pixels of `image` to the image type of the engine. Both types have
/// the same layout, so no pixel is copied.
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

        let output = linear_image(engine_image(image.clone()).unwrap()).unwrap();

        assert_eq!(output, image);
    }
}
