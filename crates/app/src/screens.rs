//! Screens of the app. Each screen has its own `State`, `Message`, `update`,
//! and `view`. `update` returns an [`Action`]: the top level does the
//! navigation, the error display, and the settings storage.

pub mod analysis;
pub mod frame_view;
pub mod roll_grid;
pub mod roll_settings;
pub mod settings;
pub mod welcome;

use std::path::PathBuf;

use iced::Task;
use inverso_project::Roll;

use crate::settings::Settings;

/// A roll and the path of its project file.
#[derive(Debug, Clone, PartialEq)]
pub struct Project {
    pub roll: Roll,
    pub file: PathBuf,
}

/// The screens that the app can show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Destination {
    Welcome,
    RollSettings,
    Analysis,
    RollGrid,
    FrameView,
    Settings,
}

/// What a screen asks the top level to do after an update.
pub enum Action<M> {
    None,
    Navigate(Destination),
    /// Close the settings screen and show the screen from before again.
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
    /// Show the frame view of the frame at this index of the open roll.
    OpenFrame(usize),
    /// Open the project file at this path.
    OpenProject(PathBuf),
    /// Save the open project now.
    SaveProject,
    /// Close the open roll and show the welcome screen.
    CloseRoll,
}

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
            Self::OpenFrame(frame) => Action::OpenFrame(frame),
            Self::OpenProject(file) => Action::OpenProject(file),
            Self::SaveProject => Action::SaveProject,
            Self::CloseRoll => Action::CloseRoll,
        }
    }
}

/// Error text with all its causes, for the error banner.
pub(crate) fn error_text(error: impl std::error::Error + Send + Sync + 'static) -> String {
    format!("{:#}", anyhow::Error::new(error))
}
