//! Operations shared by the command line and the app: analyze, render, and
//! export a roll, and preview and export a session of digital photos.

mod backend;
mod config;
#[cfg(test)]
mod decode_log;
mod defects;
mod dust;
mod engine;
mod error;
mod export_settings;
mod file_name;
mod frame_cache;
mod params;
mod pipeline;
mod print_part;
mod session;
mod thumbnail_cache;
mod view;

use std::path::Path;

pub use backend::{Backend, GpuMode, GpuNotice};
pub use config::{config_file, read_config_file, write_config_file};
pub use defects::film_axis;
pub use dust::{DetectedSpot, DustSpots, PixelRect};
pub use engine::{
    Analysis, Engine, EngineOptions, ExportJob, ExportReport, Progress, Step, detect_images,
    file_name_values, format_aspect_ratio, frame_format,
};
pub use error::{EngineError, FrameError, FrameFailure};
pub use export_settings::{ExportPreset, ExportPresets, ExportSettings, FileFormat};
pub use file_name::{FileNameTemplate, FileNameValues, TemplateError, sanitize};
pub use inverso_core::{OutputColorSpace, PrintSettings, WHITE_BALANCE_RANGE};
pub use inverso_detect::{
    ConfidenceFactors, DetectParams, DetectionFlag, FrameFormat, FrameGeometry, FrameMasks, Mask,
    Polarity, RollDetection, RollMedians, Side,
};
pub use inverso_gpu::{
    Conversion, GpuContext, GpuError, GpuInfo, PrintConversion, ViewPipeline, ViewTile,
};
pub use inverso_io::{
    BitDepth, DecodeError, DecodeWarning, DecodedFrame, ExportError, InvalidBitDepth, SourceInfo,
    SourceKind, TiffCompression, has_photo_extension, has_supported_extension, is_hidden, probe,
    probe_photo,
};
pub use inverso_print::{
    ENGINE as PRINT_ENGINE, ENGINE_CREDIT as PRINT_ENGINE_CREDIT, Film, FilmGroup, LutSize,
    OutputPath, Paper, PaperLabel, SuggestedSet, films, papers, suggested_sets,
};
pub use inverso_retouch::{DefectClass, DefectFlag, DefectMap, Disc, FilmAxis, ScratchKind};
pub use params::{FrameParams, crop_offset, effective_params, frame_curve, frame_end_points};
pub use pipeline::{DefectScan, RenderSize, Rendered, exposure_gain, reference_exposure};
pub use print_part::{EffectsView, PrintPart};
pub use session::{LARGE_PRINT_PIXELS, MAX_PRINT_PIXELS, SessionEngine, print_name_values};
pub use thumbnail_cache::ThumbnailCache;
pub use view::{FrameView, PrintView, ViewInput};

/// Decodes one frame file (RAW, DNG, TIFF, or JPEG) into linear RGB.
///
/// # Errors
///
/// Returns the decoder error if the file cannot be decoded.
pub fn load_frame(path: &Path) -> Result<DecodedFrame, DecodeError> {
    inverso_io::decode(path)
}
