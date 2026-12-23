//! Roll data model: parameters, per-frame overrides, save and load.

mod file;
mod fringe_removal;
mod metadata;
mod roll;

pub use file::{PROJECT_FILE_NAME, ProjectError, SCHEMA_VERSION, load, load_metadata, save};
pub use fringe_removal::FringeRemoval;
pub use inverso_core::{
    BwSource, ClassSettings, ColorShift, DefectSettings, FilmType, NormRect, Sensitivity,
};
pub use metadata::{CaptureDate, InvalidDate, RollMetadata};
pub use roll::{
    AreaKind, BwOutput, CropOffset, DetectionArea, DustSpot, FilmFormat, Frame, FrameOverrides,
    ManualDust, Orientation, Roll,
};
