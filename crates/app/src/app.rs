//! Top level of the app: the current screen, navigation, the error banner,
//! and the app settings.

use std::collections::HashMap;
use std::path::PathBuf;

use iced::theme::Mode;
use iced::widget::{button, column, container, image, row, text};
use iced::{Element, Event, Length, Subscription, Task, Theme, event, keyboard, system, window};

use crate::screens::{
    Action, Destination, Project, analysis, frame_view, roll_grid, roll_settings, settings, welcome,
};
use crate::settings::Settings;
use crate::theme::amber;

/// The screen that the window shows, with its state.
#[derive(Debug)]
enum Screen {
    Welcome(welcome::State),
    RollSettings(roll_settings::State),
    Analysis(analysis::State),
    RollGrid(roll_grid::State),
    FrameView(Box<frame_view::State>),
    Settings(settings::State),
}

/// State of the app window.
#[derive(Debug)]
pub struct State {
    screen: Screen,
    /// The screen to show again when the settings screen closes.
    before_settings: Option<Screen>,
    settings: Settings,
    /// `None` if the system has no config folder: then settings are not saved.
    settings_path: Option<PathBuf>,
    /// Last non-fatal error, shown in a banner until the user dismisses it.
    error: Option<String>,
    /// The open roll; `None` until the user makes or opens one.
    project: Option<Project>,
    /// The roll settings form of the running analysis, shown again on cancel.
    before_analysis: Option<roll_settings::State>,
    /// The roll grid while the frame view shows, so the selection stays.
    before_frame_view: Option<roll_grid::State>,
    /// Version of the roll parameters. Each change of the parameters
    /// increases it, so old thumbnails are not used.
    params_version: u64,
    /// Thumbnails of the open roll, by frame index and parameter version.
    thumbnails: HashMap<(usize, u64), image::Handle>,
    /// Frames that failed in the last analysis: index and error text.
    frame_errors: Vec<(usize, String)>,
    /// Follows the light or dark mode of the system.
    theme: Theme,
    /// Width of the window in logical pixels; the roll grid fits its columns to it.
    window_width: f32,
}

/// Events of the app.
#[derive(Debug, Clone)]
pub enum Message {
    Welcome(welcome::Message),
    RollSettings(roll_settings::Message),
    Analysis(analysis::Message),
    RollGrid(roll_grid::Message),
    FrameView(frame_view::Message),
    Settings(settings::Message),
    FileDropped(PathBuf),
    WindowResized(f32),
    ErrorDismissed,
    SystemThemeChanged(Mode),
}

impl State {
    /// Loads the app settings, makes the start state, and starts a roll
    /// import with `file` if there is one.
    pub fn boot(file: Option<PathBuf>) -> (Self, Task<Message>) {
        let settings_path = Settings::default_path();
        if settings_path.is_none() {
            tracing::warn!("no config folder: settings are not loaded or saved");
        }
        let settings = settings_path
            .as_deref()
            .map(Settings::load)
            .unwrap_or_default();
        let mut state = Self::new(settings, settings_path);
        let task = file.map_or_else(Task::none, |file| state.import_dropped(file));
        let theme = system::theme().map(Message::SystemThemeChanged);
        (state, Task::batch([theme, task]))
    }

    /// Makes the state on the welcome screen.
    pub fn new(settings: Settings, settings_path: Option<PathBuf>) -> Self {
        Self {
            screen: Screen::Welcome(welcome::State),
            before_settings: None,
            settings,
            settings_path,
            error: None,
            project: None,
            before_analysis: None,
            before_frame_view: None,
            params_version: 0,
            thumbnails: HashMap::new(),
            frame_errors: Vec::new(),
            theme: amber(Mode::None),
            window_width: DEFAULT_WINDOW_WIDTH,
        }
    }

    /// The screen that the window shows now.
    pub fn destination(&self) -> Destination {
        match self.screen {
            Screen::Welcome(_) => Destination::Welcome,
            Screen::RollSettings(_) => Destination::RollSettings,
            Screen::Analysis(_) => Destination::Analysis,
            Screen::RollGrid(_) => Destination::RollGrid,
            Screen::FrameView(_) => Destination::FrameView,
            Screen::Settings(_) => Destination::Settings,
        }
    }

    /// The error that the banner shows.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    pub fn theme(&self) -> Theme {
        self.theme.clone()
    }

    pub fn project(&self) -> Option<&Project> {
        self.project.as_ref()
    }

    /// The thumbnail of a frame for the current roll parameters.
    pub fn thumbnail(&self, frame: usize) -> Option<&image::Handle> {
        self.thumbnails.get(&(frame, self.params_version))
    }

    /// Frames that failed in the last analysis: index and error text.
    pub fn frame_errors(&self) -> &[(usize, String)] {
        &self.frame_errors
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        let action = match (&mut self.screen, message) {
            (Screen::Welcome(screen), Message::Welcome(message)) => {
                screen.update(message).map(Message::Welcome)
            }
            (Screen::RollSettings(screen), Message::RollSettings(message)) => {
                screen.update(message).map(Message::RollSettings)
            }
            (Screen::Analysis(screen), Message::Analysis(message)) => {
                screen.update(message).map(Message::Analysis)
            }
            (Screen::RollGrid(screen), Message::RollGrid(message)) => {
                screen.update(message).map(Message::RollGrid)
            }
            (Screen::FrameView(screen), Message::FrameView(message)) => {
                screen.update(message).map(Message::FrameView)
            }
            (Screen::Settings(screen), Message::Settings(message)) => {
                screen.update(message).map(Message::Settings)
            }
            (_, Message::FileDropped(path)) => return self.import_dropped(path),
            (screen, Message::WindowResized(width)) => {
                self.window_width = width;
                if let Screen::RollGrid(grid) = screen {
                    let _ = grid.update(roll_grid::Message::Resized(width));
                }
                Action::None
            }
            (_, Message::SystemThemeChanged(mode)) => {
                self.theme = amber(mode);
                Action::None
            }
            (_, Message::ErrorDismissed) => {
                self.error = None;
                Action::None
            }
            // A background task can finish after the user left its screen.
            (_, message) => {
                tracing::debug!(?message, "message for a screen that is not shown");
                Action::None
            }
        };
        self.perform(action)
    }

    pub fn view(&self) -> Element<'_, Message> {
        let screen = match &self.screen {
            Screen::Welcome(screen) => screen.view().map(Message::Welcome),
            Screen::RollSettings(screen) => screen.view().map(Message::RollSettings),
            Screen::Analysis(screen) => screen.view().map(Message::Analysis),
            Screen::RollGrid(screen) => screen.view().map(Message::RollGrid),
            Screen::FrameView(screen) => screen.view().map(Message::FrameView),
            Screen::Settings(screen) => screen.view().map(Message::Settings),
        };
        match &self.error {
            None => screen,
            Some(error) => column![error_banner(error), screen].into(),
        }
    }

    pub fn subscription(&self) -> Subscription<Message> {
        let screen_keys = match self.screen {
            Screen::RollGrid(_) => keyboard::listen()
                .map(|event| Message::RollGrid(roll_grid::Message::Keyboard(event))),
            Screen::FrameView(_) => keyboard::listen()
                .map(|event| Message::FrameView(frame_view::Message::Keyboard(event))),
            _ => Subscription::none(),
        };
        Subscription::batch([
            event::listen_with(|event, _status, _window| match event {
                Event::Window(window::Event::FileDropped(path)) => Some(Message::FileDropped(path)),
                Event::Window(
                    window::Event::Opened { size, .. } | window::Event::Resized(size),
                ) => Some(Message::WindowResized(size.width)),
                _ => None,
            }),
            system::theme_changes().map(Message::SystemThemeChanged),
            screen_keys,
        ])
    }

    fn perform(&mut self, action: Action<Message>) -> Task<Message> {
        match action {
            Action::None => {}
            Action::Navigate(destination) => self.navigate(destination),
            Action::Back => {
                if let Some(screen) = self.before_settings.take() {
                    self.screen = screen;
                }
            }
            Action::Run(task) => return task,
            Action::Error(error) => self.error = Some(error),
            Action::SaveSettings(settings) => self.save_settings(settings),
            Action::Analyze(project) => return self.start_analysis(*project),
            Action::Analyzed(analyzed) => {
                self.finish_analysis(*analyzed);
                self.navigate(Destination::RollGrid);
            }
            Action::OpenFrame(frame) => return self.open_frame(frame),
        }
        Task::none()
    }

    /// Keeps `project` and runs its analysis. The roll settings form is kept
    /// for a cancel.
    fn start_analysis(&mut self, project: Project) -> Task<Message> {
        let (screen, task) = analysis::State::start(project.roll.clone());
        self.project = Some(project);
        let previous = std::mem::replace(&mut self.screen, Screen::Analysis(screen));
        self.before_analysis = match previous {
            Screen::RollSettings(form) => Some(form),
            _ => None,
        };
        self.before_settings = None;
        task.map(Message::Analysis)
    }

    /// Keeps the analyzed roll, its new thumbnails, and its frame errors.
    fn finish_analysis(&mut self, analyzed: analysis::Analyzed) {
        self.before_analysis = None;
        self.before_frame_view = None;
        self.params_version += 1;
        let version = self.params_version;
        self.thumbnails = analyzed
            .thumbnails
            .into_iter()
            .map(|(frame, thumbnail)| ((frame, version), thumbnail))
            .collect();
        self.frame_errors = analyzed.failures;
        if let Some(project) = &mut self.project {
            project.roll = analyzed.roll;
        }
    }

    fn navigate(&mut self, destination: Destination) {
        let next = match destination {
            Destination::Welcome => Screen::Welcome(welcome::State),
            Destination::RollSettings => {
                Screen::RollSettings(self.before_analysis.take().unwrap_or_default())
            }
            Destination::Analysis => Screen::Analysis(analysis::State::default()),
            Destination::RollGrid => Screen::RollGrid(match self.before_frame_view.take() {
                Some(mut grid) => {
                    let _ = grid.update(roll_grid::Message::Resized(self.window_width));
                    grid
                }
                None => self.roll_grid(),
            }),
            Destination::FrameView => {
                tracing::warn!("the frame view opens only with a frame of the open roll");
                return;
            }
            Destination::Settings => Screen::Settings(settings::State::new(
                self.settings.clone(),
                self.settings_path.clone(),
            )),
        };
        let previous = std::mem::replace(&mut self.screen, next);
        self.before_settings = None;
        match destination {
            Destination::Settings => self.before_settings = Some(previous),
            Destination::Welcome => self.before_frame_view = None,
            _ => {}
        }
    }

    /// Makes the roll grid of the open roll. The tiles share the cached
    /// thumbnail handles, so the images are not uploaded again.
    fn roll_grid(&self) -> roll_grid::State {
        let frames = self.project.iter().flat_map(|project| &project.roll.frames);
        let tiles = frames
            .enumerate()
            .map(|(index, frame)| {
                let error = self
                    .frame_errors
                    .iter()
                    .find(|(failed, _)| *failed == index)
                    .map(|(_, error)| error.clone());
                roll_grid::Tile::new(index, frame, self.thumbnail(index).cloned(), error)
            })
            .collect();
        roll_grid::State::new(tiles, self.window_width)
    }

    /// Adds a dropped file or folder to the import of a new roll. The window
    /// sends one event for each dropped path.
    fn import_dropped(&mut self, path: PathBuf) -> Task<Message> {
        if self.destination() != Destination::RollSettings {
            self.navigate(Destination::RollSettings);
        }
        self.update(Message::RollSettings(roll_settings::Message::Dropped(
            vec![path],
        )))
    }

    /// Shows the frame at `frame` of the open roll in the frame view. The
    /// roll grid is kept, so "Back" restores it.
    fn open_frame(&mut self, frame: usize) -> Task<Message> {
        let Some(project) = &self.project else {
            tracing::warn!(frame, "no open roll: the frame view does not open");
            return Task::none();
        };
        let (screen, task) = frame_view::State::open(project.roll.clone(), frame);
        if let Screen::RollGrid(grid) =
            std::mem::replace(&mut self.screen, Screen::FrameView(Box::new(screen)))
        {
            self.before_frame_view = Some(grid);
        }
        self.before_settings = None;
        task.map(Message::FrameView)
    }

    fn save_settings(&mut self, settings: Settings) {
        if settings == self.settings {
            return;
        }
        self.settings = settings;
        let Some(path) = &self.settings_path else {
            return;
        };
        if let Err(error) = self.settings.save(path) {
            let message = format!("{error:#}");
            tracing::error!("{message}");
            self.error = Some(message);
        }
    }
}

/// Window width until the window reports its size.
const DEFAULT_WINDOW_WIDTH: f32 = 1024.0;

fn error_banner(error: &str) -> Element<'_, Message> {
    container(
        row![
            text(error).width(Length::Fill),
            button("Dismiss").on_press(Message::ErrorDismissed),
        ]
        .spacing(12),
    )
    .padding(8)
    .width(Length::Fill)
    .style(container::danger)
    .into()
}

#[cfg(test)]
mod tests {
    use inverso_engine::SourceKind;
    use inverso_project::{FilmFormat, FilmType, Frame, Roll};

    use super::*;
    use crate::import::Import;

    fn state() -> State {
        State::new(Settings::default(), None)
    }

    #[test]
    fn starts_on_welcome_screen() {
        assert_eq!(state().destination(), Destination::Welcome);
    }

    #[test]
    fn placeholder_screens_navigate_through_the_workflow() {
        let mut state = state();
        let steps = [
            (
                Message::Welcome(welcome::Message::NewRoll),
                Destination::RollSettings,
            ),
            (
                Message::RollSettings(roll_settings::Message::Imported(Import {
                    scans: vec![(PathBuf::from("/roll/01.tif"), SourceKind::Tiff)],
                    skipped: Vec::new(),
                })),
                Destination::RollSettings,
            ),
            (
                Message::RollSettings(roll_settings::Message::Analyze),
                Destination::Analysis,
            ),
            (
                Message::Analysis(analysis::Message::Event(analysis::Event::Done(Ok(
                    Box::new(analysis::Analyzed {
                        roll: Roll::new(FilmType::C41, FilmFormat::Mm35, Vec::new()),
                        thumbnails: vec![(0, image::Handle::from_rgba(1, 1, vec![0; 4]))],
                        failures: vec![(1, "cannot decode".to_owned())],
                    }),
                )))),
                Destination::RollGrid,
            ),
            (
                Message::RollGrid(roll_grid::Message::Opened(0)),
                Destination::FrameView,
            ),
            (
                Message::FrameView(frame_view::Message::BackToGrid),
                Destination::RollGrid,
            ),
            (
                Message::RollGrid(roll_grid::Message::CloseRoll),
                Destination::Welcome,
            ),
        ];
        for (message, expected) in steps {
            let _ = state.update(message);
            assert_eq!(state.destination(), expected);
        }
        assert!(state.project().is_some());
        assert!(state.thumbnail(0).is_some());
        assert_eq!(state.frame_errors().len(), 1);
    }

    /// A state with an open roll of `frames` frames on the roll grid.
    fn state_with_roll(frames: u32) -> State {
        let mut state = state();
        let frames = (1..=frames)
            .map(|number| Frame::new(number, format!("/roll/{number:02}.tif")))
            .collect();
        state.project = Some(Project {
            roll: Roll::new(FilmType::C41, FilmFormat::Mm35, frames),
            file: PathBuf::from("/roll/roll.inverso.toml"),
        });
        state.navigate(Destination::RollGrid);
        state
    }

    #[test]
    fn frame_view_opens_the_frame_and_escape_goes_back() {
        let mut state = state_with_roll(3);
        let _ = state.update(Message::RollGrid(roll_grid::Message::Opened(2)));
        let Screen::FrameView(view) = &state.screen else {
            panic!("expected the frame view");
        };
        assert_eq!(view.frame(), 2);

        let escape = keyboard::Event::KeyPressed {
            key: keyboard::Key::Named(keyboard::key::Named::Escape),
            modified_key: keyboard::Key::Named(keyboard::key::Named::Escape),
            physical_key: keyboard::key::Physical::Unidentified(
                keyboard::key::NativeCode::Unidentified,
            ),
            location: keyboard::Location::Standard,
            modifiers: keyboard::Modifiers::empty(),
            text: None,
            repeat: false,
        };
        let _ = state.update(Message::FrameView(frame_view::Message::Keyboard(escape)));
        assert_eq!(state.destination(), Destination::RollGrid);
    }

    #[test]
    fn grid_selection_stays_after_the_frame_view() {
        let mut state = state_with_roll(4);
        assert_eq!(state.destination(), Destination::RollGrid);
        let _ = state.update(Message::RollGrid(roll_grid::Message::Clicked(3)));
        let _ = state.update(Message::RollGrid(roll_grid::Message::Opened(3)));
        assert_eq!(state.destination(), Destination::FrameView);
        let _ = state.update(Message::FrameView(frame_view::Message::BackToGrid));
        let Screen::RollGrid(grid) = &state.screen else {
            panic!("expected the roll grid");
        };
        assert!(grid.selection().contains(&3));
    }

    #[test]
    fn cancel_returns_to_the_filled_roll_settings() {
        let mut state = state();
        let _ = state.update(Message::Welcome(welcome::Message::NewRoll));
        let _ = state.update(Message::RollSettings(roll_settings::Message::Imported(
            Import {
                scans: vec![(PathBuf::from("/roll/01.tif"), SourceKind::Tiff)],
                skipped: Vec::new(),
            },
        )));
        let _ = state.update(Message::RollSettings(roll_settings::Message::Analyze));
        assert_eq!(state.destination(), Destination::Analysis);

        let _ = state.update(Message::Analysis(analysis::Message::Cancel));

        assert_eq!(state.destination(), Destination::RollSettings);
        let Screen::RollSettings(form) = &state.screen else {
            unreachable!("the destination is the roll settings");
        };
        assert!(form.project().is_some());
    }

    #[test]
    fn dropped_file_starts_a_roll_import() {
        let mut state = state();
        let _ = state.update(Message::FileDropped(PathBuf::from("scan.raf")));
        assert_eq!(state.destination(), Destination::RollSettings);
    }

    #[test]
    fn settings_back_returns_to_previous_screen() {
        let mut state = state();
        let _ = state.update(Message::Welcome(welcome::Message::OpenSettings));
        assert_eq!(state.destination(), Destination::Settings);
        let _ = state.update(Message::Settings(settings::Message::Back));
        assert_eq!(state.destination(), Destination::Welcome);
    }

    #[test]
    fn message_for_hidden_screen_is_ignored() {
        let mut state = state();
        let _ = state.update(Message::RollGrid(roll_grid::Message::Opened(0)));
        assert_eq!(state.destination(), Destination::Welcome);
    }

    #[test]
    fn error_shows_banner_until_dismissed() {
        let mut state = state();
        let _ = state.perform(Action::Error("cannot decode".to_owned()));
        assert_eq!(state.error(), Some("cannot decode"));

        let _ = state.update(Message::ErrorDismissed);
        assert_eq!(state.error(), None);
    }

    #[test]
    fn changed_settings_are_saved() {
        let dir = std::env::temp_dir().join(format!("inverso-app-{}", std::process::id()));
        let path = dir.join("settings.toml");
        let mut state = State::new(Settings::default(), Some(path.clone()));
        let changed = Settings { version: 2 };
        let _ = state.perform(Action::SaveSettings(changed.clone()));
        assert_eq!(state.settings(), &changed);
        assert_eq!(Settings::load(&path), changed);
        let _ = std::fs::remove_dir_all(dir);
    }
}
