//! Roll operations shared by the command line and the app: analyze, render, export.

mod backend;
mod defects;
mod dust;
mod engine;
mod error;
mod frame_cache;
mod params;
mod pipeline;
mod view;

use std::path::Path;

pub use backend::{Backend, GpuMode, GpuNotice};
pub use defects::film_axis;
pub use dust::{DetectedSpot, DustSpots, PixelRect};
pub use engine::{
    Analysis, Engine, EngineOptions, ExportReport, Progress, Step, detect_images,
    format_aspect_ratio, frame_format,
};
pub use error::{EngineError, FrameError, FrameFailure};
pub use inverso_detect::{
    ConfidenceFactors, DetectParams, DetectionFlag, FrameFormat, FrameGeometry, FrameMasks, Mask,
    Polarity, RollDetection, RollMedians, Side,
};
pub use inverso_gpu::{Conversion, GpuContext, GpuError, GpuInfo, ViewPipeline, ViewTile};
pub use inverso_io::{
    DecodeError, DecodeWarning, DecodedFrame, SourceInfo, SourceKind, has_supported_extension,
    probe,
};
pub use inverso_retouch::{DefectClass, DefectFlag, DefectMap, Disc, FilmAxis, ScratchKind};
pub use params::{FrameParams, crop_offset, effective_params, frame_curve, frame_end_points};
pub use pipeline::{DefectScan, RenderSize, Rendered, exposure_gain, reference_exposure};
pub use view::{FrameView, ViewInput};

/// Decodes one frame file (RAW, DNG, TIFF, or JPEG) into linear RGB.
///
/// # Errors
///
/// Returns the decoder error if the file cannot be decoded.
pub fn load_frame(path: &Path) -> Result<DecodedFrame, DecodeError> {
    inverso_io::decode(path)
}
