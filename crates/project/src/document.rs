//! What the two project files share: the type and version check, the safe
//! write, and the relative paths.

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::ProjectError;

/// The type of a project file. The content tells it, because the user can
/// give the file another name.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FileKind {
    Roll,
    Session,
}

impl FileKind {
    /// The type of the file with the content `table`, or `None` if it is
    /// neither. Only a session has `[print]`.
    fn of(table: &toml::Table) -> Option<Self> {
        if table.contains_key("print") {
            Some(Self::Session)
        } else if table.contains_key("film") {
            Some(Self::Roll)
        } else {
            None
        }
    }

    /// The error for a file of this type that was opened as the other type.
    fn unexpected(self, path: PathBuf) -> ProjectError {
        match self {
            Self::Roll => ProjectError::RollNotSession { path },
            Self::Session => ProjectError::SessionNotRoll { path },
        }
    }
}

/// Tells the type of the project file `path` from its content.
///
/// # Errors
///
/// Returns an error if the file cannot be read, if it is not a TOML file, or if
/// it is neither a roll nor a session.
pub fn file_kind(path: &Path) -> Result<FileKind, ProjectError> {
    let text = fs::read_to_string(path).map_err(ProjectError::io(path))?;
    let table: toml::Table = toml::from_str(&text).map_err(ProjectError::parse(path))?;
    FileKind::of(&table).ok_or_else(|| ProjectError::UnknownKind {
        path: path.to_owned(),
    })
}

/// Only the version, read first. Thus a newer file gives a clear version
/// error, not a parse error about a field that this version does not know.
#[derive(Deserialize)]
struct VersionHeader {
    schema_version: u32,
}

/// Reads the project file `path` and returns its content and its version.
///
/// # Errors
///
/// Returns an error if the file cannot be read, if it is not a TOML file with
/// a version, if it is of another type than `kind`, or if its version is newer
/// than `supported`.
pub(crate) fn read(
    path: &Path,
    kind: FileKind,
    supported: u32,
) -> Result<(toml::Table, u32), ProjectError> {
    let text = fs::read_to_string(path).map_err(ProjectError::io(path))?;
    let table: toml::Table = toml::from_str(&text).map_err(ProjectError::parse(path))?;
    if let Some(found) = FileKind::of(&table).filter(|found| *found != kind) {
        return Err(found.unexpected(path.to_owned()));
    }
    let VersionHeader { schema_version } =
        toml::from_str(&text).map_err(ProjectError::parse(path))?;
    if schema_version > supported {
        return Err(ProjectError::UnsupportedVersion {
            path: path.to_owned(),
            found: schema_version,
            supported,
        });
    }
    Ok((table, schema_version))
}

/// Writes `content` to the project file `path`. The data goes to a temporary
/// file first, so an error never leaves a damaged project file.
///
/// # Errors
///
/// Returns an error if a path in `content` is not valid UTF-8 or if the file
/// cannot be written.
pub(crate) fn write(content: &impl Serialize, path: &Path) -> Result<(), ProjectError> {
    let text = toml::to_string(content).map_err(|source| ProjectError::Serialize {
        path: path.to_owned(),
        source,
    })?;
    let mut temp = path.as_os_str().to_owned();
    temp.push(".tmp");
    fs::write(&temp, text).map_err(ProjectError::io(path))?;
    fs::rename(&temp, path).map_err(|source| {
        let _ = fs::remove_file(&temp);
        ProjectError::io(path)(source)
    })
}

/// Makes `paths` relative to the folder of the project file `project`, with
/// `/` as separator, so the folder can move. A path on another drive stays
/// absolute.
pub(crate) fn make_relative<'a>(
    paths: impl Iterator<Item = &'a mut PathBuf>,
    project: &Path,
) -> Result<(), ProjectError> {
    let dir = project_dir(project).map_err(ProjectError::io(project))?;
    for path in paths {
        let absolute = std::path::absolute(&*path).map_err(ProjectError::io(project))?;
        *path = relative_to(&absolute, &dir);
    }
    Ok(())
}

/// Makes `paths` from the project file `project` absolute.
pub(crate) fn make_absolute<'a>(
    paths: impl Iterator<Item = &'a mut PathBuf>,
    project: &Path,
) -> Result<(), ProjectError> {
    let dir = project_dir(project).map_err(ProjectError::io(project))?;
    for path in paths {
        *path = normalize(&dir.join(&*path));
    }
    Ok(())
}

/// Absolute folder of the project file.
fn project_dir(path: &Path) -> io::Result<PathBuf> {
    let absolute = normalize(&std::path::absolute(path)?);
    Ok(absolute
        .parent()
        .map_or(absolute.clone(), Path::to_path_buf))
}

/// Path of the absolute `path` relative to the absolute folder `base`, with
/// `/` as separator. Returns `path` if they have no common root.
fn relative_to(path: &Path, base: &Path) -> PathBuf {
    let path = normalize(path);
    let common = path
        .components()
        .zip(base.components())
        .take_while(|(a, b)| a == b)
        .count();
    if common == 0 {
        return path;
    }
    let ups = base.components().skip(common).map(|_| "..".to_owned());
    let downs = path
        .components()
        .skip(common)
        .map(|part| part.as_os_str().to_string_lossy().into_owned());
    PathBuf::from(ups.chain(downs).collect::<Vec<_>>().join("/"))
}

/// Removes `.` and `..` parts of an absolute path without file system
/// access, so equal paths compare equal.
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            // At the root, `..` stays at the root, as the file system does.
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_to_goes_up_and_down() {
        let base = Path::new("/rolls/a");
        assert_eq!(
            relative_to(Path::new("/rolls/b/x.raf"), base),
            Path::new("../b/x.raf")
        );
        assert_eq!(
            relative_to(Path::new("/rolls/a/./x.raf"), base),
            Path::new("x.raf")
        );
    }
}
