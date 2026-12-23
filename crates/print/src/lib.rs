//! Film and paper simulation for digital photos.
//!
//! This is the only crate that uses the simulation engine. No public item
//! shows a type of the engine, so the engine can be replaced.

mod catalog;
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "only the tests render until the photo render exists"
    )
)]
mod simulation;

pub use catalog::{
    Film, FilmGroup, OutputPath, Paper, PaperLabel, SuggestedSet, films, papers, suggested_sets,
};

use inverso_core::image::ImageError;

/// Name and version of the simulation engine.
///
/// Files store it, because another version can give other colors.
pub const ENGINE: &str = "spektrafilm-rs 0.1.2-inverso.1";

/// Error of the film simulation.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum PrintError {
    #[error("unknown film \"{0}\"")]
    UnknownFilm(String),

    #[error("unknown paper \"{0}\"")]
    UnknownPaper(String),

    #[error("image size {width}x{height} is too large for the film simulation")]
    ImageTooLarge { width: usize, height: usize },

    #[error("film simulation returned an invalid image")]
    InvalidOutput(#[from] ImageError),

    /// The engine gives its errors only as text.
    #[error("film simulation failed: {0}")]
    Engine(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORKSPACE_MANIFEST: &str =
        include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../Cargo.toml"));

    #[test]
    fn engine_version_matches_the_tag_of_each_fork_package() {
        let manifest: toml::Table = WORKSPACE_MANIFEST.parse().unwrap();
        let dependencies = &manifest["workspace"]["dependencies"];

        for package in ["spektrafilm-core", "spektrafilm-gpu", "spektrafilm-math"] {
            let tag = dependencies[package]["tag"].as_str().unwrap();
            let engine = format!("spektrafilm-rs {}", tag.trim_start_matches('v'));
            assert_eq!(engine, ENGINE, "tag of {package}");
        }
    }
}
