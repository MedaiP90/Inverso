//! Film and paper simulation for digital photos.
//!
//! The public items show no type of the simulation engine, so the engine can be
//! replaced. The only exception is the interface to a GPU, [`FilmChain`].

mod catalog;
mod input;
mod lut;
mod params;
mod render;
mod simulation;
#[cfg(any(test, feature = "test-utils"))]
pub mod test_utils;

pub use catalog::{
    Film, FilmGroup, OutputPath, Paper, PaperLabel, SuggestedSet, films, papers, suggested_sets,
};
pub use input::{auto_exposure, digital_matrix, input_matrix};
pub use inverso_film_engine::film_chain::{FilmChain, FilmChainError};
pub use lut::{LutCache, LutSize, PreviewLut};
pub use render::{Effects, PrintOutput, Printer, simulation_text};

use std::error::Error;

use inverso_core::image::ImageError;

/// Name and version of the simulation engine.
///
/// Files store it, because another version can give other colors.
pub const ENGINE: &str = inverso_film_engine::NAME_AND_VERSION;

/// The credit for the film data and the engine, which each application must show.
pub const ENGINE_CREDIT: &str = inverso_film_engine::CREDIT;

/// Error of the film simulation.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum PrintError {
    #[error("unknown film \"{0}\"")]
    UnknownFilm(String),

    #[error("unknown paper \"{0}\"")]
    UnknownPaper(String),

    #[error(
        "the film simulation cannot make ProPhoto RGB files; use sRGB, Display P3, or Adobe RGB"
    )]
    UnsupportedColorSpace,

    #[error("image size {width}x{height} is too large for the film simulation")]
    ImageTooLarge { width: usize, height: usize },

    #[error("film simulation returned an invalid image")]
    InvalidOutput(#[from] ImageError),

    /// The source has no fixed type, because no public item shows a type of the engine.
    #[error("film simulation failed")]
    Engine(#[source] Box<dyn Error + Send + Sync>),

    #[error("the print was cancelled")]
    Cancelled,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_files_store_the_name_and_the_version_of_the_engine_crate() {
        let (name, version) = ENGINE.split_once(' ').unwrap();

        assert_eq!(name, "inverso-film-engine");
        assert!(version.starts_with(|digit: char| digit.is_ascii_digit()));
    }
}
