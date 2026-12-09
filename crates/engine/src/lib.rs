//! Roll operations shared by the command line and the app: analyze, render, export.

use std::path::Path;

pub use inverso_io::{DecodeError, DecodeWarning, DecodedFrame, SourceInfo, SourceKind};

/// Decodes one frame file (RAW, DNG, TIFF, or JPEG) into linear RGB.
///
/// # Errors
///
/// Returns the decoder error if the file cannot be decoded.
pub fn load_frame(path: &Path) -> Result<DecodedFrame, DecodeError> {
    inverso_io::decode(path)
}
