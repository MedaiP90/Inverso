//! Screens of the app. Each screen has its own `State`, `Message`, `update`,
//! and `view`. `update` returns an [`Action`]: the top level does the
//! navigation, the error display, and the settings storage.

pub mod about;
pub mod analysis;
pub mod export;
pub mod frame_view;
pub mod presets;
pub mod print_import;
pub mod print_view;
pub mod roll_grid;
pub mod roll_settings;
pub mod session_grid;
pub mod settings;
pub mod source_files;
pub mod welcome;

mod light_table;
mod metadata_form;
pub mod print_controls;
mod print_note;
mod print_table;
mod render_queue;
mod selection;
mod viewer;

use std::path::{Path, PathBuf};

use iced::Task;
use iced::futures::channel::oneshot;
use inverso_engine::{ExportPresets, Film, PRINT_ENGINE, Paper, films, papers};
use inverso_project::{
    FringeRemoval, LoadedSession, PrintEngine, PrintOverrides, PrintSession, ProjectError, Roll,
};

use crate::edit::{Command, Turn};
use crate::session_edit::SessionCommand;
use crate::settings::Settings;

/// A roll and the path of its project file.
#[derive(Debug, Clone, PartialEq)]
pub struct Project {
    pub roll: Roll,
    pub file: PathBuf,
}

impl Project {
    /// The name of the roll: the folder that holds its project file.
    pub fn name(&self) -> String {
        roll_name(&self.file)
    }
}

/// A session of digital prints and the path of its file.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionProject {
    pub session: PrintSession,
    pub file: PathBuf,
}

impl SessionProject {
    /// The name of the session: the folder that holds its file.
    pub fn name(&self) -> String {
        roll_name(&self.file)
    }
}

/// The open document. The app has one at a time.
#[derive(Debug, Clone, PartialEq)]
#[expect(clippy::large_enum_variant, reason = "only one value exists at a time")]
pub enum Document {
    Roll(Project),
    Session(SessionProject),
}

impl Document {
    /// Writes the document to its file.
    pub fn save(&self) -> Result<(), ProjectError> {
        match self {
            Self::Roll(project) => inverso_project::save(&project.roll, &project.file),
            Self::Session(project) => {
                inverso_project::save_session(&project.session, &project.file)
            }
        }
    }

    pub fn file(&self) -> &Path {
        match self {
            Self::Roll(project) => &project.file,
            Self::Session(project) => &project.file,
        }
    }

    /// The word for the document in a text for the user.
    pub fn noun(&self) -> &'static str {
        match self {
            Self::Roll(_) => "roll",
            Self::Session(_) => "session",
        }
    }
}

/// Loads the session file `path` for the films and papers of this app.
pub(crate) fn load_session(path: &Path) -> Result<LoadedSession, ProjectError> {
    let films: Vec<&str> = films().iter().map(Film::id).collect();
    let papers: Vec<&str> = papers().iter().map(Paper::id).collect();
    let engine = PrintEngine {
        version: PRINT_ENGINE,
        films: &films,
        papers: &papers,
    };
    inverso_project::load_session(path, &engine)
}

/// The name of a roll or a session: the folder that holds its file `file`.
pub fn roll_name(file: &Path) -> String {
    file.parent()
        .and_then(Path::file_name)
        .unwrap_or(file.as_os_str())
        .to_string_lossy()
        .into_owned()
}

/// The screens that the app can show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Destination {
    Welcome,
    RollSettings,
    /// The "Print digital photos" dialog over the welcome screen.
    PrintImport,
    Analysis,
    RollGrid,
    FrameView,
    SessionGrid,
    PrintView,
    /// The app settings dialog over the current screen.
    Settings,
    /// The "Manage presets" dialog, in place of the app settings dialog.
    Presets,
    /// The "About Inverso" dialog, in place of the app settings dialog.
    About,
    /// The export dialog over the grid of the roll or the session.
    Export,
}

/// What a screen asks the top level to do after an update.
pub enum Action<M> {
    None,
    Navigate(Destination),
    /// Close the dialog over the screen: the app settings or the export.
    Back,
    /// Run a background task. Its messages go back to the screen.
    Run(Task<M>),
    /// Show a non-fatal error in the banner.
    Error(String),
    /// Keep and save changed app settings.
    SaveSettings(Settings),
    /// Keep the new project and show the analysis.
    Analyze(Box<Project>),
    /// Keep the analyzed roll and show the roll grid.
    Analyzed(Box<analysis::Analyzed>),
    /// Keep the new session and load its photos.
    LoadSession(Box<SessionProject>),
    /// Show the grid of the open session with these thumbnails.
    SessionLoaded(Box<analysis::Thumbnails>),
    /// Show the frame at this index of the open roll in the frame view, or the
    /// photo at this index of the open session in the print view.
    OpenFrame(usize),
    /// Open the project file at this path.
    OpenProject(PathBuf),
    /// Remove the project file at this path from the recent projects.
    ForgetRecentProject(PathBuf),
    /// Save the open roll or session now.
    SaveProject,
    /// Keep this table as the last export of the open document and run the
    /// export task. Its messages go back to the dialog.
    StartExport(toml::Table, Task<M>),
    /// Keep and save the changed export presets.
    SaveExportPresets(ExportPresets),
    /// Close the open roll or session and show the welcome screen.
    CloseDocument,
    /// Apply an edit of the open roll as one undo step.
    Edit(Command),
    /// Apply one step of a continuous drag; see [`Action::DragEnd`].
    Drag(Command),
    /// End the drag: its steps make one undo step.
    DragEnd,
    /// Measure the color shift of the scanning lens, then turn on the color
    /// fringe removal of the roll with the result.
    MeasureLens,
    /// Set the color fringe removal of the roll as one undo step.
    SetFringeRemoval(FringeRemoval),
    /// Apply one step of a drag of a fringe removal slider; see
    /// [`Action::DragEnd`].
    DragFringeRemoval(FringeRemoval),
    /// Set these values of the open session as one undo step.
    SetSessionValues(PrintOverrides),
    /// Apply one step of a drag of these session values; see
    /// [`Action::DragEnd`].
    DragSessionValues(PrintOverrides),
    /// Apply an edit of the open session as one undo step.
    EditSession(SessionCommand),
    /// Apply one step of a continuous drag in the open session; see
    /// [`Action::DragEnd`].
    DragSession(SessionCommand),
    /// Copy the overrides of the frame or the photo at this index.
    CopySettings(usize),
    /// Paste the copied overrides to the frames or the photos at these indices.
    PasteSettings(Vec<usize>),
    /// Clear the overrides of the frames or the photos at these indices.
    ResetFrames(Vec<usize>),
    /// Change the orientation of the frames or the photos at these indices.
    Orient(Vec<usize>, Turn),
    /// Ask the user `question`, then apply the command that `build` makes
    /// from the roll and the frame at `frame`. The command is made after the
    /// answer, so it starts from the current roll.
    ApplyToRoll {
        frame: usize,
        build: BuildCommand,
        question: &'static str,
    },
}

/// Makes an "Apply to roll" command from the roll and a frame index;
/// `None` if there is nothing to apply.
pub type BuildCommand = fn(&Roll, usize) -> Option<Command>;

impl<M: Send + 'static> Action<M> {
    /// Converts the messages of a `Run` task with `wrap`.
    pub fn map<N: Send + 'static>(self, wrap: impl FnMut(M) -> N + Send + 'static) -> Action<N> {
        match self {
            Self::None => Action::None,
            Self::Navigate(destination) => Action::Navigate(destination),
            Self::Back => Action::Back,
            Self::Run(task) => Action::Run(task.map(wrap)),
            Self::Error(error) => Action::Error(error),
            Self::SaveSettings(settings) => Action::SaveSettings(settings),
            Self::Analyze(project) => Action::Analyze(project),
            Self::Analyzed(analyzed) => Action::Analyzed(analyzed),
            Self::LoadSession(project) => Action::LoadSession(project),
            Self::SessionLoaded(thumbnails) => Action::SessionLoaded(thumbnails),
            Self::OpenFrame(frame) => Action::OpenFrame(frame),
            Self::OpenProject(file) => Action::OpenProject(file),
            Self::ForgetRecentProject(file) => Action::ForgetRecentProject(file),
            Self::SaveProject => Action::SaveProject,
            Self::StartExport(last, task) => Action::StartExport(last, task.map(wrap)),
            Self::SaveExportPresets(presets) => Action::SaveExportPresets(presets),
            Self::CloseDocument => Action::CloseDocument,
            Self::Edit(command) => Action::Edit(command),
            Self::Drag(command) => Action::Drag(command),
            Self::DragEnd => Action::DragEnd,
            Self::MeasureLens => Action::MeasureLens,
            Self::SetFringeRemoval(value) => Action::SetFringeRemoval(value),
            Self::DragFringeRemoval(value) => Action::DragFringeRemoval(value),
            Self::SetSessionValues(values) => Action::SetSessionValues(values),
            Self::DragSessionValues(values) => Action::DragSessionValues(values),
            Self::EditSession(command) => Action::EditSession(command),
            Self::DragSession(command) => Action::DragSession(command),
            Self::CopySettings(frame) => Action::CopySettings(frame),
            Self::PasteSettings(frames) => Action::PasteSettings(frames),
            Self::ResetFrames(frames) => Action::ResetFrames(frames),
            Self::Orient(frames, turn) => Action::Orient(frames, turn),
            Self::ApplyToRoll {
                frame,
                build,
                question,
            } => Action::ApplyToRoll {
                frame,
                build,
                question,
            },
        }
    }
}

/// A file dialog with `title` that starts in `folder`, if it exists.
pub(crate) fn file_dialog(title: &str, folder: Option<&Path>) -> rfd::AsyncFileDialog {
    let dialog = rfd::AsyncFileDialog::new().set_title(title);
    match folder.filter(|folder| folder.is_dir()) {
        Some(folder) => dialog.set_directory(folder),
        None => dialog,
    }
}

/// Opens the folder that holds `file` in the file manager of the system.
pub(crate) fn open_folder(file: &Path) {
    if let Some(folder) = file.parent() {
        open_directory(folder);
    }
}

/// Opens `folder` in the file manager of the system. The file manager runs
/// on its own; an error goes to the log only.
pub(crate) fn open_directory(folder: &Path) {
    let program = if cfg!(target_os = "macos") {
        "open"
    } else if cfg!(target_os = "windows") {
        "explorer"
    } else {
        "xdg-open"
    };
    let mut command = std::process::Command::new(program);
    command.arg(folder);
    // A thread waits for the launcher, so it does not stay as a zombie process.
    std::thread::spawn(move || {
        if let Err(error) = command.status() {
            tracing::warn!("cannot open the folder with {program}: {error}");
        }
    });
}

/// Runs `work` on its own thread, because blocking work must not stop the async
/// executor of the window. The receiver gives the result, or an error if `work`
/// panics.
pub(crate) fn on_thread<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> oneshot::Receiver<T> {
    let (sender, receiver) = oneshot::channel();
    // The send fails only when nothing waits for the result.
    std::thread::spawn(move || _ = sender.send(work()));
    receiver
}

/// Error text with all its causes, for the error banner.
pub(crate) fn error_text(error: impl std::error::Error + Send + Sync + 'static) -> String {
    format!("{:#}", anyhow::Error::new(error))
}
