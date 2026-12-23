//! Import: turns the files and folders that the user selected or dropped into
//! the list of film scans or digital photos.

use std::path::{Path, PathBuf};

use inverso_engine::{DecodeError, SourceKind};

/// Finds the kind of a file, or refuses it: `probe` for film scans, and
/// `probe_photo` for digital photos.
pub type FormatCheck = fn(&Path) -> Result<SourceKind, DecodeError>;

/// Result of one import: the image files and the files that were skipped.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Import {
    pub files: Vec<(PathBuf, SourceKind)>,
    /// One message for each skipped file, with the reason.
    pub skipped: Vec<String>,
}

/// Checks `paths` by their content with `check`. A folder adds all its files (not its
/// subfolders). Hidden files are never images, so they are ignored without a
/// message.
///
/// The files are read, so call this function off the UI thread.
pub fn import(paths: &[PathBuf], check: FormatCheck) -> Import {
    let mut result = Import::default();
    for path in paths {
        if path.is_dir() {
            match folder_files(path) {
                Ok(files) => files.iter().for_each(|file| result.add(file, check)),
                Err(error) => result.skipped.push(error),
            }
        } else {
            result.add(path, check);
        }
    }
    result
}

impl Import {
    fn add(&mut self, file: &Path, check: FormatCheck) {
        match check(file) {
            Ok(kind) => self.files.push((file.to_owned(), kind)),
            Err(error) => self.skipped.push(error.to_string()),
        }
    }
}

fn folder_files(folder: &Path) -> Result<Vec<PathBuf>, String> {
    let entries = std::fs::read_dir(folder)
        .map_err(|error| format!("cannot read the folder {}: {error}", folder.display()))?;
    Ok(entries
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.is_file() && !is_hidden(path))
        .collect())
}

/// For example the `._*` metadata files that macOS writes on non-Apple drives.
fn is_hidden(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| name.to_string_lossy().starts_with('.'))
}

#[cfg(test)]
mod tests {
    use inverso_engine::{probe, probe_photo};

    use super::*;

    /// A folder "roll" with scans and other files, and one RAW file next to it.
    fn mixed_folder(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("inverso-import-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let folder = dir.join("roll");
        std::fs::create_dir_all(folder.join("subfolder")).unwrap();
        let jpeg = [0xff, 0xd8, 0xff, 0xe0];
        let files: [(&str, &[u8]); 6] = [
            ("roll/01.tif", b"II*\0"),
            ("roll/02.jpg", &jpeg),
            ("roll/notes.txt", b"text"),
            ("roll/photo.png", b"\x89PNG\r\n\x1a\n"),
            ("roll/._01.tif", b"II*\0"),
            ("single.RAF", b"FUJIFILM"),
        ];
        for (name, bytes) in files {
            std::fs::write(dir.join(name), bytes).unwrap();
        }
        dir
    }

    #[test]
    fn import_filters_a_mixed_file_list() {
        let dir = mixed_folder("scans");
        let folder = dir.join("roll");

        let mut result = import(&[folder.clone(), dir.join("single.RAF")], probe);
        result.files.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            result.files,
            [
                (folder.join("01.tif"), SourceKind::Tiff),
                (folder.join("02.jpg"), SourceKind::Jpeg),
                (dir.join("single.RAF"), SourceKind::Raw),
            ]
        );
        result.skipped.sort();
        assert_eq!(result.skipped.len(), 2);
        assert!(result.skipped[0].contains("notes.txt"));
        assert!(result.skipped[1].contains("photo.png"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn png_is_a_digital_photo() {
        let dir = mixed_folder("photos");
        let folder = dir.join("roll");

        let result = import(std::slice::from_ref(&folder), probe_photo);

        let png = (folder.join("photo.png"), SourceKind::Png);
        assert!(result.files.contains(&png));
        assert_eq!(result.files.len(), 3);
        assert_eq!(result.skipped.len(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
