//! New roll dialog: import of the scan files and the roll settings (film
//! type and its B&W settings, format, flat field, inner margin, advanced detection
//! parameters, roll metadata).

mod advanced;

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use iced::widget::{
    button, column, container, pick_list, row, scrollable, space, text, text_input, toggler,
};
use iced::{Center, Element, Fill, Task};
use inverso_engine::{DecodeWarning, DetectParams, SourceKind};
use inverso_project::{BwOutput, BwSource, FilmFormat, FilmType, Frame, PROJECT_FILE_NAME, Roll};

use self::advanced::Advanced;
use super::metadata_form::{self, MetadataForm};
use super::{Action, Destination, Project, file_dialog};
use crate::import::{Import, import};
use crate::presets::Presets;
use crate::theme::{self, Icon, MONO, MUTED, icon, icon_button, readout, rule, section_label};

// Only the film types that the processing supports.
const FILM_TYPES: [FilmType; 3] = [FilmType::C41, FilmType::Bw, FilmType::E6];
const BW_SOURCES: [BwSource; 2] = [BwSource::Luminance, BwSource::Green];
const BW_OUTPUTS: [BwOutput; 2] = [BwOutput::Gray, BwOutput::Rgb];

/// Largest inner margin in percent. A larger margin removes too much of the image.
const MAX_INNER_MARGIN_PERCENT: f32 = 20.0;

/// Width of the dialog.
const WIDTH: f32 = 640.0;
/// Largest height of the dialog body; a longer body scrolls.
const MAX_BODY_HEIGHT: f32 = 460.0;
/// Width of the labels in front of the settings.
const LABEL_WIDTH: f32 = 150.0;

#[derive(Debug)]
pub struct State {
    /// Scan files sorted by path, so files of one folder are sorted by name.
    scans: BTreeMap<PathBuf, SourceKind>,
    /// Messages for the files of the last imports that are not scans.
    skipped: Vec<String>,
    film: FilmType,
    /// B&W settings; used only for a B&W film.
    bw_source: BwSource,
    bw_output: BwOutput,
    format: FilmFormat,
    /// Each frame starts mirrored: the scans show the back of the film.
    mirror: bool,
    flat_field: Option<PathBuf>,
    /// Inner margin in percent, as the user typed it.
    inner_margin: String,
    /// The folder for the project file, chosen by the user when the scans
    /// come from more than one folder.
    project_folder: Option<Folder>,
    advanced: Advanced,
    metadata: MetadataForm,
    /// Where the file dialogs start; `None` lets the system choose.
    default_folder: Option<PathBuf>,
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
            bw_source: BwSource::default(),
            bw_output: BwOutput::default(),
            format: FilmFormat::default(),
            mirror: false,
            flat_field: None,
            inner_margin: format!("{:.1}", DetectParams::default().inner_margin * 100.0),
            project_folder: None,
            advanced: Advanced::default(),
            metadata: MetadataForm::default(),
            default_folder: None,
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
    BwSourceSelected(BwSource),
    BwOutputSelected(BwOutput),
    FormatSelected(FilmFormat),
    MirrorToggled(bool),
    PickFlatField,
    /// Result of the flat-field dialog: `None` if the user cancelled it.
    FlatFieldPicked(Option<Import>),
    ClearFlatField,
    InnerMarginChanged(String),
    ProjectFolderSelected(Folder),
    ToggleAdvanced,
    /// New text of the advanced field at this index.
    AdvancedChanged(usize, String),
    ResetAdvanced,
    Metadata(metadata_form::Message),
    Analyze,
}

impl State {
    /// Sets the folder where the file dialogs start.
    pub fn set_default_folder(&mut self, folder: Option<PathBuf>) {
        self.default_folder = folder;
    }

    /// Takes the preset library that the metadata form suggests.
    pub fn set_presets(&mut self, presets: &Presets) {
        self.metadata.set_presets(presets);
    }

    /// A file dialog with `title` that starts in the default folder.
    fn dialog(&self, title: &str) -> rfd::AsyncFileDialog {
        file_dialog(title, self.default_folder.as_deref())
    }

    pub fn update(&mut self, message: Message) -> Action<Message> {
        match message {
            Message::Back => Action::Navigate(Destination::Welcome),
            Message::AddFolder => Action::Run(Task::perform(
                {
                    let dialog = self.dialog("Import the scans of a folder");
                    async move {
                        let folders = dialog.pick_folders().await;
                        import(&dialog_paths(folders))
                    }
                },
                Message::Imported,
            )),
            Message::AddFiles => Action::Run(Task::perform(
                {
                    let dialog = self.dialog("Import scans");
                    async move { import(&dialog_paths(dialog.pick_files().await)) }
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
            Message::BwSourceSelected(source) => {
                self.bw_source = source;
                Action::None
            }
            Message::BwOutputSelected(output) => {
                self.bw_output = output;
                Action::None
            }
            Message::FormatSelected(format) => {
                self.format = format;
                Action::None
            }
            Message::MirrorToggled(mirror) => {
                self.mirror = mirror;
                Action::None
            }
            Message::PickFlatField => Action::Run(Task::perform(
                {
                    let dialog = self.dialog("Select the flat-field photo");
                    async move {
                        let file = dialog.pick_file().await?;
                        Some(import(&[file.path().to_path_buf()]))
                    }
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
            Message::ToggleAdvanced => {
                self.advanced.toggle();
                Action::None
            }
            Message::AdvancedChanged(index, value) => {
                self.advanced.set(index, value);
                Action::None
            }
            Message::ResetAdvanced => {
                self.advanced.reset();
                Action::None
            }
            Message::Metadata(message) => {
                self.metadata.update(message);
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
            .map(|(number, source)| {
                let mut frame = Frame::new(number, source);
                frame.overrides.mirror = self.mirror;
                frame
            })
            .collect();
        if frames.is_empty() {
            return None;
        }
        let mut roll = Roll::new(self.film, self.format, frames);
        roll.bw_source = self.bw_source;
        roll.bw_output = self.bw_output;
        roll.flat_field = self.flat_field.clone();
        roll.detect_params.inner_margin = inner_margin;
        self.advanced.apply(self.film, &mut roll.detect_params)?;
        roll.metadata = self.metadata.metadata()?;
        Some(Project { roll, file })
    }

    /// The new roll dialog.
    pub fn view(&self) -> Element<'_, Message> {
        let mut roll = column![field(
            "Film type",
            pick_list(FILM_TYPES, Some(self.film), Message::FilmSelected)
        )]
        .spacing(10);
        if self.film.is_gray() {
            roll = roll
                .push(field(
                    "B&W channel",
                    pick_list(BW_SOURCES, Some(self.bw_source), Message::BwSourceSelected),
                ))
                .push(field(
                    "Export as",
                    pick_list(BW_OUTPUTS, Some(self.bw_output), Message::BwOutputSelected),
                ));
        }
        roll = roll.extend([
            field(
                "Format",
                pick_list(FilmFormat::ALL, Some(self.format), Message::FormatSelected),
            ),
            field(
                "Flip horizontally",
                toggler(self.mirror)
                    .label("For scans from the back of the film")
                    .on_toggle(Message::MirrorToggled),
            ),
            field(
                "Inner margin (%)",
                text_input("1.5", &self.inner_margin)
                    .on_input(Message::InnerMarginChanged)
                    .width(80),
            ),
        ]);
        if self.inner_margin_fraction().is_none() {
            roll = roll.push(
                text(format!(
                    "The inner margin must be a number from 0 to {MAX_INNER_MARGIN_PERCENT}."
                ))
                .size(12)
                .style(text::warning),
            );
        }
        let folders = self.scan_folders();
        if folders.len() > 1 {
            roll = roll.push(field(
                "Save the project in",
                pick_list(
                    folders,
                    self.project_folder.clone(),
                    Message::ProjectFolderSelected,
                )
                .placeholder("Select a scan folder"),
            ));
        }
        let body = scrollable(
            column![
                section_label("Scans"),
                self.scans_view(),
                rule(),
                section_label("Roll"),
                roll,
                rule(),
                section_label("Metadata"),
                self.metadata.view().map(Message::Metadata),
                rule(),
                section_label("Flat field"),
                self.flat_field_view(),
                rule(),
                self.advanced.view(self.film),
            ]
            .spacing(12)
            .padding(iced::Padding::ZERO.bottom(12)),
        );
        let body = container(body).max_height(MAX_BODY_HEIGHT);
        theme::dialog(Icon::Film, "New roll", WIDTH, body, self.footer())
    }

    /// The project file and the buttons that close the dialog.
    fn footer(&self) -> Element<'_, Message> {
        let file = self.project_file();
        // The project is saved after the analysis, so an existing file is replaced.
        let note = match &file {
            None => text("Add scans to make the roll").color(MUTED),
            Some(file) if file.exists() => text(format!(
                "{} exists: \"Analyze\" replaces it. To keep it, open it from the start screen.",
                file.display()
            ))
            .style(text::warning),
            Some(file) => text(file.display().to_string()).font(MONO).color(MUTED),
        };
        let analyze = button(
            row![icon(Icon::ScanLine), text("Analyze")]
                .spacing(6)
                .align_y(Center),
        )
        .style(button::primary)
        .on_press_maybe(self.project().map(|_| Message::Analyze));
        row![
            note.size(12).width(Fill),
            button("Cancel")
                .style(button::secondary)
                .on_press(Message::Back),
            analyze,
        ]
        .spacing(12)
        .align_y(Center)
        .into()
    }

    fn scans_view(&self) -> Element<'_, Message> {
        let mut section = column![
            row![
                readout(self.scans.len().to_string(), 32.0),
                text("scans").color(MUTED),
                space().width(Fill),
                icon_button(Icon::FolderPlus, "Add folder…", Some(Message::AddFolder)),
                icon_button(Icon::Files, "Add files…", Some(Message::AddFiles)),
                icon_button(
                    Icon::Eraser,
                    "Clear",
                    (!self.scans.is_empty() || !self.skipped.is_empty())
                        .then_some(Message::ClearScans)
                ),
            ]
            .spacing(8)
            .align_y(Center),
            text("You can also drop files or folders on the window.")
                .size(12)
                .color(MUTED),
        ]
        .spacing(8);
        if let Some(warning) = self.jpeg_warning() {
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

    fn flat_field_view(&self) -> Element<'_, Message> {
        let name = self.flat_field.as_deref().map_or_else(
            || "None: the frames are not corrected".to_owned(),
            |file| file.display().to_string(),
        );
        row![
            text(name).font(MONO).size(12).color(MUTED).width(Fill),
            icon_button(Icon::FolderOpen, "Select…", Some(Message::PickFlatField)),
            icon_button(
                Icon::Eraser,
                "Clear",
                self.flat_field.is_some().then_some(Message::ClearFlatField)
            ),
        ]
        .spacing(8)
        .align_y(Center)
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

/// A setting with its label on the left.
fn field<'a>(label: &'a str, input: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    row![text(label).size(14).width(LABEL_WIDTH), input.into()]
        .spacing(8)
        .align_y(Center)
        .into()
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
    fn bw_settings_go_into_the_roll() {
        let mut state = State::default();
        let _ = state.update(imported(&[("/roll/01.RAF", SourceKind::Raw)]));
        let _ = state.update(Message::FilmSelected(FilmType::Bw));
        let _ = state.update(Message::BwSourceSelected(BwSource::Green));
        let _ = state.update(Message::BwOutputSelected(BwOutput::Rgb));

        let roll = state.project().unwrap().roll;

        assert_eq!(roll.film, FilmType::Bw);
        assert_eq!(roll.bw_source, BwSource::Green);
        assert_eq!(roll.bw_output, BwOutput::Rgb);
    }

    #[test]
    fn mirror_setting_mirrors_each_frame() {
        let mut state = State::default();
        let _ = state.update(imported(&[
            ("/roll/01.RAF", SourceKind::Raw),
            ("/roll/02.RAF", SourceKind::Raw),
        ]));
        let mirrors = |state: &State| -> Vec<bool> {
            let frames = state.project().unwrap().roll.frames;
            frames.iter().map(|frame| frame.overrides.mirror).collect()
        };
        assert_eq!(mirrors(&state), [false, false]);

        let _ = state.update(Message::MirrorToggled(true));

        assert_eq!(mirrors(&state), [true, true]);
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
    fn metadata_goes_into_the_roll_only_when_valid() {
        let mut state = State::default();
        let _ = state.update(imported(&[("/roll/01.RAF", SourceKind::Raw)]));
        let typed = |field, value: &str| {
            Message::Metadata(metadata_form::Message::Typed(field, value.to_owned()))
        };
        let _ = state.update(typed(metadata_form::Field::FilmStock, "Ilford HP5"));
        let _ = state.update(typed(metadata_form::Field::Iso, "0"));
        assert!(state.project().is_none());

        let _ = state.update(typed(metadata_form::Field::Iso, "400"));

        let metadata = state.project().unwrap().roll.metadata;
        assert_eq!(metadata.film_stock, "Ilford HP5");
        assert_eq!(metadata.iso.map(|iso| iso.get()), Some(400));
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
