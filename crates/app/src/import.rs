//! Roll import: turns the files and folders that the user selected or
//! dropped into the list of scan files.

use std::path::{Path, PathBuf};

use inverso_engine::SourceKind;

/// Result of one import: the scan files and the files that were skipped.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Import {
    pub scans: Vec<(PathBuf, SourceKind)>,
    /// One message for each skipped file, with the reason.
    pub skipped: Vec<String>,
}

/// Checks `paths` by their content. A folder adds all its files (not its
/// subfolders). Hidden files are never scans, so they are ignored without a
/// message.
///
/// The files are read, so call this function off the UI thread.
pub fn import(paths: &[PathBuf]) -> Import {
    let mut result = Import::default();
    for path in paths {
        if path.is_dir() {
            match folder_files(path) {
                Ok(files) => files.iter().for_each(|file| result.add(file)),
                Err(error) => result.skipped.push(error),
            }
        } else {
            result.add(path);
        }
    }
    result
}

impl Import {
    fn add(&mut self, file: &Path) {
        match inverso_engine::probe(file) {
            Ok(kind) => self.scans.push((file.to_owned(), kind)),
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
    use super::*;

    #[test]
    fn import_filters_a_mixed_file_list() {
        let dir = std::env::temp_dir().join(format!("inverso-import-{}", std::process::id()));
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

        let mut result = import(&[folder.clone(), dir.join("single.RAF")]);
        result.scans.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            result.scans,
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
}
