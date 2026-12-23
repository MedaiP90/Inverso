//! Errors of the project files.

use std::io;
use std::path::{Path, PathBuf};

/// Error of the project file save and load.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ProjectError {
    #[error("cannot access {path}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },

    #[error("{path} is not a valid project file")]
    Parse {
        path: PathBuf,
        #[source]
        source: toml::de::Error,
    },

    #[error("cannot write the project file {path}")]
    Serialize {
        path: PathBuf,
        #[source]
        source: toml::ser::Error,
    },

    #[error(
        "{path} has project format version {found}, but this version of Inverso reads only \
         version {supported} or earlier; update Inverso to open it"
    )]
    UnsupportedVersion {
        path: PathBuf,
        found: u32,
        supported: u32,
    },

    #[error("{path} is a session of digital prints, not a roll")]
    SessionNotRoll { path: PathBuf },

    #[error("{path} is a roll, not a session of digital prints")]
    RollNotSession { path: PathBuf },

    #[error("{path} is not a roll and not a session of digital prints")]
    UnknownKind { path: PathBuf },

    #[error("{path} uses the unknown film \"{film}\"")]
    UnknownFilm { path: PathBuf, film: String },

    #[error("{path} uses the unknown paper \"{paper}\"")]
    UnknownPaper { path: PathBuf, paper: String },
}

impl ProjectError {
    /// Adds the project file `path` to an I/O error.
    pub(crate) fn io(path: &Path) -> impl Fn(io::Error) -> Self {
        move |source| Self::Io {
            path: path.to_owned(),
            source,
        }
    }

    /// Adds the project file `path` to a parse error.
    pub(crate) fn parse(path: &Path) -> impl Fn(toml::de::Error) -> Self {
        move |source| Self::Parse {
            path: path.to_owned(),
            source,
        }
    }
}
