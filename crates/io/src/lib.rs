//! Decoding of RAW, TIFF, JPEG, and PNG files, export, metadata, and ICC profiles.

mod decode;
mod exif_ifd;
mod export;
mod icc;
mod metadata;
mod orientation;
mod photo_info;
mod raster;
mod raw;
mod xmp;

pub use decode::{
    DecodeWarning, DecodedFrame, SourceInfo, SourceKind, WhiteBalance, decode, decode_photo,
    has_photo_extension, has_supported_extension, is_hidden, probe, probe_photo, read_source_info,
};
pub use export::{
    BitDepth, DEFAULT_JPEG_QUALITY, ExportError, ExportFormat, ExportOptions, InvalidBitDepth,
    TiffCompression, export,
};
pub use metadata::{MetadataBlock, MetadataTemplate};
pub use orientation::ExifOrientation;
pub use photo_info::{PhotoInfo, read_photo_info};

use std::error::Error as StdError;
use std::path::{Path, PathBuf};

/// Error when an input file cannot be decoded.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum DecodeError {
    #[error("cannot read {path}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("cannot open {path}: unsupported format ({reason})")]
    UnsupportedFormat { path: PathBuf, reason: String },

    #[error("cannot open {path}: unsupported camera ({reason})")]
    UnsupportedCamera { path: PathBuf, reason: String },

    #[error("cannot open {path}: the file is damaged or incomplete")]
    Corrupt {
        path: PathBuf,
        #[source]
        source: Box<dyn StdError + Send + Sync>,
    },
}

impl DecodeError {
    pub(crate) fn unsupported_format(path: &Path, reason: impl Into<String>) -> Self {
        Self::UnsupportedFormat {
            path: path.to_owned(),
            reason: reason.into(),
        }
    }

    pub(crate) fn unsupported_camera(path: &Path, reason: impl Into<String>) -> Self {
        Self::UnsupportedCamera {
            path: path.to_owned(),
            reason: reason.into(),
        }
    }

    pub(crate) fn corrupt(path: &Path, source: impl Into<Box<dyn StdError + Send + Sync>>) -> Self {
        Self::Corrupt {
            path: path.to_owned(),
            source: source.into(),
        }
    }
}
