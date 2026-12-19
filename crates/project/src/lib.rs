//! Roll data model: parameters, per-frame overrides, save and load.

mod file;
mod metadata;
mod roll;

pub use file::{PROJECT_FILE_NAME, ProjectError, SCHEMA_VERSION, load, load_metadata, save};
pub use inverso_core::{BwSource, ClassSettings, DefectSettings, FilmType, NormRect, Sensitivity};
pub use metadata::{CaptureDate, InvalidDate, RollMetadata};
pub use roll::{
    AreaKind, BwOutput, CropOffset, DetectionArea, DustSpot, FilmFormat, Frame, FrameOverrides,
    ManualDust, Orientation, Roll,
};
