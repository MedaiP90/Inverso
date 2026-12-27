//! "Print digital photos" dialog: import of the photos of a new session.

use std::path::PathBuf;

use iced::widget::{button, column, container, pick_list, row, scrollable, text};
use iced::{Center, Element, Fill, Task};
use inverso_engine::{PRINT_ENGINE, probe_photo};
use inverso_project::{PrintSession, SESSION_FILE_NAME, SessionPhoto};

use super::source_files::{self, Folder, SourceFiles};
use super::{Action, Destination, SessionProject, file_dialog};
use crate::import::{Import, import};
use crate::theme::{self, Icon, MONO, MUTED, icon, section_label};

/// Width of the dialog.
const WIDTH: f32 = 640.0;
/// Largest height of the dialog body; a longer body scrolls.
const MAX_BODY_HEIGHT: f32 = 460.0;

#[derive(Debug, Default)]
pub struct State {
    photos: SourceFiles,
    /// The folder for the session file, chosen by the user when the photos
    /// come from more than one folder.
    session_folder: Option<Folder>,
    /// Where the file dialogs start; `None` lets the system choose.
    default_folder: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub enum Message {
    Back,
    AddFolder,
    AddFiles,
    /// Files or folders dropped into the window.
    Dropped(Vec<PathBuf>),
    Imported(Import),
    ClearPhotos,
    SessionFolderSelected(Folder),
    /// Make the session and load its photos.
    Continue,
    /// Open the session that the folder already has.
    OpenExisting,
}

impl State {
    /// Sets the folder where the file dialogs start.
    pub fn set_default_folder(&mut self, folder: Option<PathBuf>) {
        self.default_folder = folder;
    }

    fn dialog(&self, title: &str) -> rfd::AsyncFileDialog {
        file_dialog(title, self.default_folder.as_deref())
    }

    pub fn update(&mut self, message: Message) -> Action<Message> {
        match message {
            Message::Back => Action::Navigate(Destination::Welcome),
            Message::AddFolder => Action::Run(Task::perform(
                source_files::pick_folders(
                    self.dialog("Import the photos of a folder"),
                    probe_photo,
                ),
                Message::Imported,
            )),
            Message::AddFiles => Action::Run(Task::perform(
                source_files::pick_files(self.dialog("Import digital photos"), probe_photo),
                Message::Imported,
            )),
            Message::Dropped(paths) => Action::Run(Task::perform(
                async move { import(&paths, probe_photo) },
                Message::Imported,
            )),
            Message::Imported(result) => {
                self.photos.add(result);
                Action::None
            }
            Message::ClearPhotos => {
                self.photos.clear();
                Action::None
            }
            Message::SessionFolderSelected(folder) => {
                self.session_folder = Some(folder);
                Action::None
            }
            Message::Continue => match self.new_session() {
                Some(project) => Action::LoadSession(Box::new(project)),
                None => Action::None,
            },
            Message::OpenExisting => match self.existing_session() {
                Some(file) => Action::OpenProject(file),
                None => Action::None,
            },
        }
    }

    /// The new session and its file. `None` while the photos or the folder
    /// are missing, and if the folder already has a session: the app never
    /// replaces it.
    pub fn new_session(&self) -> Option<SessionProject> {
        let file = self.session_file().filter(|file| !file.exists())?;
        let photos = self.photos.files().map(SessionPhoto::new).collect();
        Some(SessionProject {
            session: PrintSession::new(PRINT_ENGINE, photos),
            file,
        })
    }

    /// The session file that is already in the folder of the photos.
    fn existing_session(&self) -> Option<PathBuf> {
        self.session_file().filter(|file| file.exists())
    }

    /// The session file in the folder of the photos, or in the folder that the
    /// user chose when the photos come from more than one folder.
    fn session_file(&self) -> Option<PathBuf> {
        let folders = source_files::folders(self.photos.files());
        let folder = source_files::project_folder(&folders, self.session_folder.as_ref())?;
        Some(folder.join(SESSION_FILE_NAME))
    }

    pub fn view(&self) -> Element<'_, Message> {
        let mut body = column![
            section_label("Photos"),
            self.photos.view(
                "photo",
                Message::AddFolder,
                Message::AddFiles,
                Message::ClearPhotos
            ),
        ]
        .spacing(12)
        .padding(iced::Padding::ZERO.bottom(12));
        let folders = source_files::folders(self.photos.files());
        if folders.len() > 1 {
            body = body.push(
                row![
                    text("Save the session in").size(14),
                    pick_list(
                        folders,
                        self.session_folder.clone(),
                        Message::SessionFolderSelected,
                    )
                    .placeholder("Select a photo folder"),
                ]
                .spacing(8)
                .align_y(Center),
            );
        }
        let body = container(scrollable(body)).max_height(MAX_BODY_HEIGHT);
        theme::dialog(
            Icon::Images,
            "Print digital photos",
            WIDTH,
            body,
            self.footer(),
        )
    }

    /// The session file and the buttons that close the dialog.
    fn footer(&self) -> Element<'_, Message> {
        let existing = self.existing_session();
        let note = match (&existing, self.session_file()) {
            (Some(file), _) => text(format!(
                "{} exists. Open this session, or cancel.",
                file.display()
            ))
            .style(text::warning),
            (None, Some(file)) => text(file.display().to_string()).font(MONO).color(MUTED),
            (None, None) => text("Add photos to make the session").color(MUTED),
        };
        let (glyph, label, message) = if existing.is_some() {
            (
                Icon::FolderOpen,
                "Open session",
                Some(Message::OpenExisting),
            )
        } else {
            let message = self.new_session().map(|_| Message::Continue);
            (Icon::ArrowRight, "Continue", message)
        };
        row![
            note.size(12).width(Fill),
            button("Cancel")
                .style(button::secondary)
                .on_press(Message::Back),
            button(row![icon(glyph), text(label)].spacing(6).align_y(Center))
                .style(button::primary)
                .on_press_maybe(message),
        ]
        .spacing(12)
        .align_y(Center)
        .into()
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use inverso_engine::SourceKind;

    use super::*;

    fn state_with(files: &[PathBuf]) -> State {
        let mut state = State::default();
        let _ = state.update(Message::Imported(Import {
            files: files
                .iter()
                .map(|file| (file.clone(), SourceKind::Raw))
                .collect(),
            skipped: Vec::new(),
        }));
        state
    }

    #[test]
    fn continue_makes_a_session_with_default_settings() {
        let mut state = state_with(&["/photos/b.raf".into(), "/photos/a.png".into()]);

        let Action::LoadSession(project) = state.update(Message::Continue) else {
            panic!("the photos must load");
        };

        let photos = vec![
            SessionPhoto::new("/photos/a.png"),
            SessionPhoto::new("/photos/b.raf"),
        ];
        assert_eq!(project.session, PrintSession::new(PRINT_ENGINE, photos));
        assert_eq!(project.file, Path::new("/photos").join(SESSION_FILE_NAME));
    }

    #[test]
    fn photos_from_many_folders_need_a_session_folder() {
        let mut state = state_with(&["/a/1.raf".into(), "/b/2.raf".into()]);
        assert!(state.new_session().is_none());

        let folder = Folder::from(Path::new("/b"));
        let _ = state.update(Message::SessionFolderSelected(folder));

        let file = state.new_session().map(|project| project.file);
        assert_eq!(file, Some(Path::new("/b").join(SESSION_FILE_NAME)));
    }

    #[test]
    fn an_existing_session_is_opened_and_not_replaced() {
        let dir = std::env::temp_dir().join(format!("inverso-existing-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(SESSION_FILE_NAME);
        std::fs::write(&file, "").unwrap();
        let mut state = state_with(&[dir.join("a.raf")]);

        assert!(matches!(state.update(Message::Continue), Action::None));
        let action = state.update(Message::OpenExisting);

        assert!(matches!(action, Action::OpenProject(opened) if opened == file));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
