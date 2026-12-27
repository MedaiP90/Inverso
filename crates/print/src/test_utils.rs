//! Helper for the GPU fallback tests of this crate and of other crates (feature
//! `test-utils`).

use std::sync::atomic::AtomicBool;

use inverso_film_engine::film_chain::{FilmChain, FilmChainError, FilmChainParams};
use inverso_film_engine::math::image::ImageBuf;

/// A GPU that gives this error for each photo.
#[derive(Clone, Debug)]
pub struct FailingChain(pub FilmChainError);

impl FilmChain for FailingChain {
    fn run(&self, _: &FilmChainParams<'_>, _: &AtomicBool) -> Result<ImageBuf, FilmChainError> {
        Err(self.0.clone())
    }
}
