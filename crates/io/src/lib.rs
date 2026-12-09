//! Decoding of RAW, TIFF, and JPEG files, export, metadata, and ICC profiles.

mod decode;

pub use decode::{decode_raw, decode_tiff};

use std::error::Error as StdError;
use std::path::PathBuf;

/// Error when an input file cannot be decoded.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum DecodeError {
    #[error("cannot decode RAW file {path}")]
    Raw {
        path: PathBuf,
        #[source]
        source: Box<dyn StdError + Send + Sync>,
    },

    #[error("cannot decode image file {path}")]
    Image {
        path: PathBuf,
        #[source]
        source: Box<dyn StdError + Send + Sync>,
    },

    #[error("unsupported data in {path}: {reason}")]
    Unsupported { path: PathBuf, reason: String },

    #[error("decoded data of {path} is not a valid image")]
    InvalidImage {
        path: PathBuf,
        #[source]
        source: inverso_core::ImageError,
    },
}
