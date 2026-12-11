//! Roll data model: parameters, per-frame overrides, save and load.

mod file;
mod roll;

pub use file::{PROJECT_FILE_NAME, ProjectError, SCHEMA_VERSION, load, save};
pub use inverso_core::NormRect;
pub use roll::{
    CropOffset, DustCorrections, FilmFormat, FilmType, Frame, FrameOverrides, Orientation, Roll,
};
