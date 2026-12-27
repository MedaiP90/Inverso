//! The list of imported image files, for the dialogs that make a new roll or
//! a new session of digital prints.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};

use iced::widget::{column, row, space, text};
use iced::{Center, Element, Fill};
use inverso_engine::{DecodeWarning, SourceKind};

use crate::import::{FormatCheck, Import, import};
use crate::theme::{Icon, MONO, MUTED, icon_button, readout};

/// The imported files, and the messages for the skipped files.
#[derive(Debug, Default)]
pub struct SourceFiles {
    /// Sorted by path, so files of one folder are sorted by name.
    files: BTreeMap<PathBuf, SourceKind>,
    /// Messages for the skipped files of the last import.
    skipped: Vec<String>,
}

/// A folder with imported files, in the list of folders for the project file.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Folder(PathBuf);

impl From<&Path> for Folder {
    fn from(path: &Path) -> Self {
        Self(path.to_owned())
    }
}

impl fmt::Display for Folder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.display().fmt(f)
    }
}

impl SourceFiles {
    /// Adds the files of an import. The skipped files are those of this import only.
    pub fn add(&mut self, result: Import) {
        self.files.extend(result.files);
        self.skipped = result.skipped;
    }

    pub fn clear(&mut self) {
        self.files.clear();
        self.skipped.clear();
    }

    pub fn files(&self) -> impl Iterator<Item = &PathBuf> {
        self.files.keys()
    }

    /// Warning for JPEG files, `None` if there is no JPEG file. `noun` is one
    /// file in the text, for example "scan".
    pub fn jpeg_warning(&self, noun: &str) -> Option<String> {
        let count = self
            .files
            .values()
            .filter(|kind| **kind == SourceKind::Jpeg)
            .count();
        (count > 0).then(|| format!("{count} JPEG {noun}(s): {}", DecodeWarning::CameraToneCurve))
    }

    /// The number of files, the import buttons, and the warnings. `noun` is
    /// one file in the text, for example "scan".
    pub fn view<'a, M: Clone + 'a>(
        &'a self,
        noun: &str,
        add_folder: M,
        add_files: M,
        clear: M,
    ) -> Element<'a, M> {
        let can_clear = !self.files.is_empty() || !self.skipped.is_empty();
        let mut section = column![
            row![
                readout(self.files.len().to_string(), 32.0),
                text(format!("{noun}s")).color(MUTED),
                space().width(Fill),
                icon_button(Icon::FolderPlus, "Add folder…", Some(add_folder)),
                icon_button(Icon::Files, "Add files…", Some(add_files)),
                icon_button(Icon::Eraser, "Clear", can_clear.then_some(clear)),
            ]
            .spacing(8)
            .align_y(Center),
            text("You can also drop files or folders on the window.")
                .size(12)
                .color(MUTED),
        ]
        .spacing(8);
        if let Some(warning) = self.jpeg_warning(noun) {
            section = section.push(text(warning).size(12).style(text::warning));
        }
        if !self.skipped.is_empty() {
            section = section.push(
                text(format!("Skipped {} file(s):", self.skipped.len()))
                    .size(12)
                    .style(text::warning),
            );
            for reason in &self.skipped {
                section = section.push(text(reason).font(MONO).size(11).color(MUTED));
            }
        }
        section.into()
    }
}

/// The folders that hold `files`, sorted.
pub fn folders<'a>(files: impl Iterator<Item = &'a PathBuf>) -> Vec<Folder> {
    files
        .filter_map(|file| file.parent().map(Folder::from))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// The folder for the project file: the only folder of the files, or the
/// folder that the user chose when there is more than one.
pub fn project_folder(folders: &[Folder], chosen: Option<&Folder>) -> Option<PathBuf> {
    let folder = match folders {
        [folder] => folder,
        _ => chosen.filter(|chosen| folders.contains(chosen))?,
    };
    Some(folder.0.clone())
}

/// Shows `dialog` for folders and imports their files.
pub async fn pick_folders(dialog: rfd::AsyncFileDialog, check: FormatCheck) -> Import {
    import(&paths(dialog.pick_folders().await), check)
}

/// Shows `dialog` for files and imports them.
pub async fn pick_files(dialog: rfd::AsyncFileDialog, check: FormatCheck) -> Import {
    import(&paths(dialog.pick_files().await), check)
}

fn paths(handles: Option<Vec<rfd::FileHandle>>) -> Vec<PathBuf> {
    handles
        .unwrap_or_default()
        .iter()
        .map(|handle| handle.path().to_path_buf())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_skipped_files_of_the_last_import_stay() {
        let import = |file: &str, skipped: &[&str]| Import {
            files: vec![(PathBuf::from(file), SourceKind::Raw)],
            skipped: skipped.iter().map(|&reason| reason.to_owned()).collect(),
        };
        let mut files = SourceFiles::default();

        files.add(import("/roll/02.RAF", &["notes.txt", "list.txt"]));
        files.add(import("/roll/01.RAF", &["scan.txt"]));

        assert_eq!(files.skipped, ["scan.txt"]);
        let names: Vec<_> = files.files().collect();
        assert_eq!(
            names,
            [Path::new("/roll/01.RAF"), Path::new("/roll/02.RAF")]
        );
    }
}
