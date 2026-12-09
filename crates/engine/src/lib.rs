//! Roll operations shared by the command line and the app: analyze, render, export.

use std::path::Path;

use inverso_core::CameraImage;
pub use inverso_io::DecodeError;

/// Decodes one frame file into linear camera RGB.
///
/// Files with a `.tif` or `.tiff` extension go to the TIFF decoder. All other
/// files go to the RAW decoder.
///
/// # Errors
///
/// Returns the decoder error if the file cannot be decoded.
pub fn load_frame(path: &Path) -> Result<CameraImage, DecodeError> {
    if is_tiff(path) {
        inverso_io::decode_tiff(path)
    } else {
        inverso_io::decode_raw(path)
    }
}

fn is_tiff(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("tif") || ext.eq_ignore_ascii_case("tiff"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_tiff_matches_extension_without_case() {
        assert!(is_tiff(Path::new("a/scan.TIF")));
        assert!(is_tiff(Path::new("scan.tiff")));
        assert!(!is_tiff(Path::new("scan.RAF")));
        assert!(!is_tiff(Path::new("scan")));
    }
}
