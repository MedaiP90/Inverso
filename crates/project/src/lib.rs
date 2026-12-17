//! Roll data model: parameters, per-frame overrides, save and load.

mod file;
mod roll;

pub use file::{PROJECT_FILE_NAME, ProjectError, SCHEMA_VERSION, load, save};
pub use inverso_core::{BwSource, ClassSettings, DefectSettings, FilmType, NormRect, Sensitivity};
pub use roll::{
    AreaKind, BwOutput, CropOffset, DetectionArea, DustSpot, FilmFormat, Frame, FrameOverrides,
    ManualDust, Orientation, Roll,
};
