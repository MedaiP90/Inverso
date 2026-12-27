//! Errors of the roll operations.

use std::path::PathBuf;

use inverso_core::{DensityError, FilmBaseError, FlatFieldError};
use inverso_io::{DecodeError, ExportError};
use inverso_print::PrintError;

use crate::session::MAX_PRINT_PIXELS;

/// Error of one frame. It stops only that frame, not the roll operation.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum FrameError {
    #[error(transparent)]
    Decode(#[from] DecodeError),

    #[error("flat-field correction failed")]
    FlatField(#[from] FlatFieldError),

    #[error(transparent)]
    Print(#[from] PrintError),

    #[error(transparent)]
    Export(#[from] ExportError),

    #[error(
        "the photo is too large to print: {:.1} megapixels, the limit is {}",
        *pixels as f64 / 1e6,
        MAX_PRINT_PIXELS / 1_000_000
    )]
    PrintTooLarge { pixels: usize },

    #[error("cannot encode the metadata")]
    Metadata(#[source] std::io::Error),

    #[error("cannot write the defect debug images to {path}")]
    DebugImages {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

/// A frame that failed, with its index in the roll.
#[derive(Debug, thiserror::Error)]
#[error("frame {index}: {error}")]
pub struct FrameFailure {
    pub index: usize,
    #[source]
    pub error: FrameError,
}

/// Error that stops a full roll operation.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum EngineError {
    #[error("the roll has no frames")]
    NoFrames,

    #[error("the operation was cancelled")]
    Cancelled,

    #[error("the roll is not analyzed yet")]
    NotAnalyzed,

    #[error("frame index {index} is out of range: the roll has {count} frames")]
    FrameIndex { index: usize, count: usize },

    #[error("cannot open the flat-field photo")]
    FlatFieldDecode(#[source] DecodeError),

    #[error("the flat-field photo cannot be used")]
    FlatField(#[source] FlatFieldError),

    #[error("all {} frames failed", .0.len())]
    AllFramesFailed(Vec<FrameFailure>),

    #[error("cannot estimate the film base")]
    FilmBase(#[from] FilmBaseError),

    #[error("cannot find the density end points")]
    Density(#[from] DensityError),

    /// The film, the paper, or the color space of a print cannot be used.
    #[error(transparent)]
    Print(#[from] PrintError),

    #[error("the part is empty or not inside the print")]
    PrintPart,

    #[error("invalid export settings")]
    ExportSettings(#[source] ExportError),

    #[error("cannot create the output folder {path}")]
    OutputDir {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("cannot start the worker threads")]
    Threads(#[from] rayon::ThreadPoolBuildError),

    #[error(transparent)]
    Frame(#[from] FrameError),
}
