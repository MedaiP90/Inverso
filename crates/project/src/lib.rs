//! Data model of the rolls and of the sessions of digital prints: settings,
//! changes for each photo, save and load.

mod document;
mod error;
mod file;
mod fringe_removal;
mod metadata;
mod roll;
mod session;
mod session_file;

pub use document::{FileKind, file_kind};
pub use error::ProjectError;
pub use file::{PROJECT_FILE_NAME, SCHEMA_VERSION, load, load_metadata, save};
pub use fringe_removal::FringeRemoval;
pub use inverso_core::{
    BwSource, ClassSettings, ColorShift, DefectSettings, FilmType, NormRect, PrintSettings,
    Sensitivity,
};
pub use metadata::{CaptureDate, InvalidDate, RollMetadata};
pub use roll::{
    AreaKind, BwOutput, CropOffset, DetectionArea, DustSpot, FilmFormat, Frame, FrameOverrides,
    MAX_ROTATION_DEGREES, ManualDust, Orientation, Roll,
};
pub use session::{PhotoGeometry, PrintOverrides, PrintSession, SessionPhoto, SessionSettings};
pub use session_file::{
    LoadedSession, PrintEngine, SESSION_FILE_NAME, SESSION_SCHEMA_VERSION, load_session,
    save_session,
};
