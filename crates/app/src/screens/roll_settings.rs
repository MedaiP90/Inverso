//! New roll: import of the scan files and the roll settings (film type,
//! format, flat field, inner margin).

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use iced::widget::{button, column, pick_list, row, scrollable, text, text_input};
use iced::{Element, Length, Task};
use inverso_engine::{DecodeWarning, DetectParams, SourceKind};
use inverso_project::{FilmFormat, FilmType, Frame, PROJECT_FILE_NAME, Roll};

use super::{Action, Destination, Project};
use crate::import::{Import, import};

// Only the film types and formats that the processing supports.
const FILM_TYPES: [FilmType; 1] = [FilmType::C41];
const FILM_FORMATS: [FilmFormat; 1] = [FilmFormat::Mm35];

/// Largest inner margin in percent. A larger margin removes too much of the image.
const MAX_INNER_MARGIN_PERCENT: f32 = 20.0;

#[derive(Debug)]
pub struct State {
    /// Scan files sorted by path, so files of one folder are sorted by name.
    scans: BTreeMap<PathBuf, SourceKind>,
    /// Messages for the files of the last imports that are not scans.
    skipped: Vec<String>,
    film: FilmType,
    format: FilmFormat,
    flat_field: Option<PathBuf>,
    /// Inner margin in percent, as the user typed it.
    inner_margin: String,
    /// The folder for the project file, chosen by the user when the scans
    /// come from more than one folder.
    project_folder: Option<Folder>,
}

/// A scan folder in the project folder list.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Folder(PathBuf);

impl std::fmt::Display for Folder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.display().fmt(f)
    }
}

impl Default for State {
    fn default() -> Self {
        Self {
            scans: BTreeMap::new(),
            skipped: Vec::new(),
            film: FilmType::default(),
            format: FilmFormat::default(),
            flat_field: None,
            inner_margin: format!("{:.1}", DetectParams::default().inner_margin * 100.0),
            project_folder: None,
        }
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    Back,
    AddFolder,
    AddFiles,
    /// Files or folders dropped into the window.
    Dropped(Vec<PathBuf>),
    Imported(Import),
    ClearScans,
    FilmSelected(FilmType),
    FormatSelected(FilmFormat),
    PickFlatField,
    /// Result of the flat-field dialog: `None` if the user cancelled it.
    FlatFieldPicked(Option<Import>),
    ClearFlatField,
    InnerMarginChanged(String),
    ProjectFolderSelected(Folder),
    Analyze,
}

impl State {
    pub fn update(&mut self, message: Message) -> Action<Message> {
        match message {
            Message::Back => Action::Navigate(Destination::Welcome),
            Message::AddFolder => Action::Run(Task::perform(
                async {
                    let folders = rfd::AsyncFileDialog::new()
                        .set_title("Import the scans of a folder")
                        .pick_folders()
                        .await;
                    import(&dialog_paths(folders))
                },
                Message::Imported,
            )),
            Message::AddFiles => Action::Run(Task::perform(
                async {
                    let files = rfd::AsyncFileDialog::new()
                        .set_title("Import scans")
                        .pick_files()
                        .await;
                    import(&dialog_paths(files))
                },
                Message::Imported,
            )),
            Message::Dropped(paths) => Action::Run(Task::perform(
                async move { import(&paths) },
                Message::Imported,
            )),
            Message::Imported(result) => {
                self.add(result);
                Action::None
            }
            Message::ClearScans => {
                self.scans.clear();
                self.skipped.clear();
                Action::None
            }
            Message::FilmSelected(film) => {
                self.film = film;
                Action::None
            }
            Message::FormatSelected(format) => {
                self.format = format;
                Action::None
            }
            Message::PickFlatField => Action::Run(Task::perform(
                async {
                    let file = rfd::AsyncFileDialog::new()
                        .set_title("Select the flat-field photo")
                        .pick_file()
                        .await?;
                    Some(import(&[file.path().to_path_buf()]))
                },
                Message::FlatFieldPicked,
            )),
            Message::FlatFieldPicked(None) => Action::None,
            Message::FlatFieldPicked(Some(mut result)) => match result.scans.pop() {
                Some((file, _)) => {
                    self.flat_field = Some(file);
                    Action::None
                }
                None => Action::Error(result.skipped.join("\n")),
            },
            Message::ClearFlatField => {
                self.flat_field = None;
                Action::None
            }
            Message::InnerMarginChanged(value) => {
                self.inner_margin = value;
                Action::None
            }
            Message::ProjectFolderSelected(folder) => {
                self.project_folder = Some(folder);
                Action::None
            }
            Message::Analyze => match self.project() {
                Some(project) => Action::Analyze(Box::new(project)),
                None => Action::None,
            },
        }
    }

    /// Warning for JPEG scans, `None` if there is no JPEG scan.
    pub fn jpeg_warning(&self) -> Option<String> {
        let count = self
            .scans
            .values()
            .filter(|kind| **kind == SourceKind::Jpeg)
            .count();
        (count > 0).then(|| format!("{count} JPEG scan(s): {}", DecodeWarning::CameraToneCurve))
    }

    /// The new roll and its project file, `None` while the settings are not
    /// complete or not valid.
    pub fn project(&self) -> Option<Project> {
        let inner_margin = self.inner_margin_fraction()?;
        let file = self.project_file()?;
        let frames: Vec<Frame> = (1..)
            .zip(self.frame_files())
            .map(|(number, source)| Frame::new(number, source))
            .collect();
        if frames.is_empty() {
            return None;
        }
        let mut roll = Roll::new(self.film, self.format, frames);
        roll.flat_field = self.flat_field.clone();
        roll.detect_params.inner_margin = inner_margin;
        Some(Project { roll, file })
    }

    pub fn view(&self) -> Element<'_, Message> {
        let mut form = column![
            text("New roll").size(24),
            self.scans_view(),
            row![
                text("Film type").width(120),
                pick_list(FILM_TYPES, Some(self.film), Message::FilmSelected),
            ]
            .spacing(8),
            row![
                text("Format").width(120),
                pick_list(FILM_FORMATS, Some(self.format), Message::FormatSelected),
            ]
            .spacing(8),
            self.flat_field_view(),
            row![
                text("Inner margin (%)").width(120),
                text_input("1.5", &self.inner_margin)
                    .on_input(Message::InnerMarginChanged)
                    .width(80),
            ]
            .spacing(8),
        ]
        .spacing(12);
        if self.inner_margin_fraction().is_none() {
            form = form.push(text(format!(
                "The inner margin must be a number from 0 to {MAX_INNER_MARGIN_PERCENT}."
            )));
        }
        let folders = self.scan_folders();
        if folders.len() > 1 {
            form = form.push(
                row![
                    text("Save the project in").width(120),
                    pick_list(
                        folders,
                        self.project_folder.clone(),
                        Message::ProjectFolderSelected
                    )
                    .placeholder("Select a scan folder"),
                ]
                .spacing(8),
            );
        }
        // The project is saved after the analysis, so an existing file is replaced.
        if let Some(file) = self.project_file().filter(|file| file.exists()) {
            form = form.push(
                text(format!(
                    "{} already exists: \"Analyze\" replaces it. To keep it, use \"Open project…\" on the start screen.",
                    file.display()
                ))
                .style(text::warning),
            );
        }
        let analyze = button("Analyze").on_press_maybe(self.project().map(|_| Message::Analyze));
        form = form.push(row![button("Back").on_press(Message::Back), analyze].spacing(12));
        scrollable(form.padding(16).width(Length::Fill)).into()
    }

    fn scans_view(&self) -> Element<'_, Message> {
        let mut section = column![
            text(format!("Scans: {}", self.scans.len())),
            row![
                button("Add folder…").on_press(Message::AddFolder),
                button("Add files…").on_press(Message::AddFiles),
                button("Clear").on_press_maybe(
                    (!self.scans.is_empty() || !self.skipped.is_empty())
                        .then_some(Message::ClearScans)
                ),
            ]
            .spacing(8),
            text("You can also drop files or folders into the window.").size(12),
        ]
        .spacing(8);
        if let Some(warning) = self.jpeg_warning() {
            section = section.push(text(warning).style(text::warning));
        }
        if !self.skipped.is_empty() {
            section = section.push(text(format!("Skipped {} file(s):", self.skipped.len())));
            for reason in &self.skipped {
                section = section.push(text(reason).size(12));
            }
        }
        section.into()
    }

    fn flat_field_view(&self) -> Element<'_, Message> {
        let name = self
            .flat_field
            .as_deref()
            .map_or_else(|| "None".to_owned(), |file| file.display().to_string());
        row![
            text("Flat field").width(120),
            text(name),
            button("Select…").on_press(Message::PickFlatField),
            button("Clear")
                .on_press_maybe(self.flat_field.is_some().then_some(Message::ClearFlatField)),
        ]
        .spacing(8)
        .into()
    }

    /// Adds the scans of an import. The skipped files are those of this import only.
    fn add(&mut self, result: Import) {
        self.scans.extend(result.scans);
        self.skipped = result.skipped;
    }

    /// The scan files without the flat-field photo, which is not a frame.
    fn frame_files(&self) -> impl Iterator<Item = &PathBuf> {
        self.scans
            .keys()
            .filter(|file| Some(*file) != self.flat_field.as_ref())
    }

    fn scan_folders(&self) -> Vec<Folder> {
        self.frame_files()
            .filter_map(|file| file.parent().map(|folder| Folder(folder.to_path_buf())))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    /// The project file in the scan folder, or in the folder that the user
    /// chose when the scans come from more than one folder.
    fn project_file(&self) -> Option<PathBuf> {
        let folders = self.scan_folders();
        let folder = match folders.as_slice() {
            [folder] => folder,
            _ => self
                .project_folder
                .as_ref()
                .filter(|chosen| folders.contains(chosen))?,
        };
        Some(folder.0.join(PROJECT_FILE_NAME))
    }

    fn inner_margin_fraction(&self) -> Option<f32> {
        let percent: f32 = self.inner_margin.trim().parse().ok()?;
        (0.0..=MAX_INNER_MARGIN_PERCENT)
            .contains(&percent)
            .then_some(percent / 100.0)
    }
}

fn dialog_paths(handles: Option<Vec<rfd::FileHandle>>) -> Vec<PathBuf> {
    handles
        .unwrap_or_default()
        .iter()
        .map(|handle| handle.path().to_path_buf())
        .collect()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    fn imported(scans: &[(&str, SourceKind)]) -> Message {
        Message::Imported(Import {
            scans: scans
                .iter()
                .map(|(file, kind)| (PathBuf::from(file), *kind))
                .collect(),
            skipped: vec!["cannot open notes.txt: unsupported format".to_owned()],
        })
    }

    #[test]
    fn jpeg_scan_shows_warning() {
        let mut state = State::default();
        let _ = state.update(imported(&[("/roll/01.tif", SourceKind::Tiff)]));
        assert_eq!(state.jpeg_warning(), None);
        let _ = state.update(imported(&[("/roll/02.jpg", SourceKind::Jpeg)]));
        assert!(
            state
                .jpeg_warning()
                .is_some_and(|warning| warning.starts_with("1 JPEG"))
        );
    }

    #[test]
    fn analyze_builds_the_roll() {
        let mut state = State::default();
        let _ = state.update(imported(&[
            ("/roll/02.RAF", SourceKind::Raw),
            ("/roll/01.RAF", SourceKind::Raw),
            ("/roll/flat.RAF", SourceKind::Raw),
        ]));
        assert_eq!(state.skipped.len(), 1);
        let _ = state.update(Message::FlatFieldPicked(Some(Import {
            scans: vec![(PathBuf::from("/roll/flat.RAF"), SourceKind::Raw)],
            skipped: Vec::new(),
        })));
        let _ = state.update(Message::InnerMarginChanged("2".to_owned()));

        let Action::Analyze(project) = state.update(Message::Analyze) else {
            panic!("Analyze must start the analysis");
        };
        let mut expected = Roll::new(
            FilmType::C41,
            FilmFormat::Mm35,
            vec![Frame::new(1, "/roll/01.RAF"), Frame::new(2, "/roll/02.RAF")],
        );
        expected.flat_field = Some(PathBuf::from("/roll/flat.RAF"));
        expected.detect_params.inner_margin = 0.02;
        assert_eq!(project.roll, expected);
        assert_eq!(project.file, Path::new("/roll").join(PROJECT_FILE_NAME));
    }

    #[test]
    fn analyze_needs_scans_and_a_valid_margin() {
        let mut state = State::default();
        assert!(state.project().is_none());
        let _ = state.update(imported(&[("/roll/01.tif", SourceKind::Tiff)]));
        assert!(state.project().is_some());
        let _ = state.update(Message::InnerMarginChanged("30".to_owned()));
        assert!(state.project().is_none());
    }

    #[test]
    fn scans_from_many_folders_need_a_project_folder() {
        let mut state = State::default();
        let _ = state.update(imported(&[
            ("/a/01.tif", SourceKind::Tiff),
            ("/b/02.tif", SourceKind::Tiff),
        ]));
        assert!(state.project().is_none());
        let _ = state.update(Message::ProjectFolderSelected(Folder(PathBuf::from("/b"))));
        assert_eq!(
            state.project().map(|project| project.file),
            Some(Path::new("/b").join(PROJECT_FILE_NAME))
        );
    }
}
