//! Roll data model: parameters, per-frame overrides, save and load.

mod file;
mod roll;

pub use file::{PROJECT_FILE_NAME, ProjectError, SCHEMA_VERSION, load, save};
pub use roll::{FilmFormat, FilmType, Frame, FrameOverrides, Roll};
