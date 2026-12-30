//! Top level of the app: the current screen, navigation, the error banner,
//! the app settings, and the save and open of the project file.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use iced::keyboard::Key;
use iced::widget::{button, column, container, image, row, stack, text};
use iced::{Element, Event, Length, Size, Subscription, Task, Theme, event, keyboard, window};
use inverso_core::ColorShift;
use inverso_engine::{
    Backend, Engine, ExportPresets, GpuMode, GpuNotice, PRINT_ENGINE, SessionEngine, ThumbnailCache,
};
use inverso_project::{
    FileKind, FrameOverrides, FringeRemoval, LoadedSession, PrintOverrides, PrintSession, Roll,
    RollMetadata, file_kind,
};

use crate::edit::{Command, Turn};
use crate::history::History;
use crate::presets::Presets;
use crate::preview::orient_handle;
use crate::screens::{
    Action, BuildCommand, Destination, Document, Project, SessionProject, about, analysis,
    error_text, export, frame_view, load_session, on_thread, presets, print_import, print_view,
    roll_grid, roll_settings, session_grid, settings, welcome,
};
use crate::session_edit::SessionCommand;
use crate::settings::{Settings, WindowSize};
use crate::theme::{self, amber};
use crate::widgets::renderer_probe;

/// The screen that the window shows, with its state.
#[derive(Debug)]
enum Screen {
    Welcome(welcome::State),
    /// The new roll dialog over the welcome screen.
    RollSettings(Box<roll_settings::State>, welcome::State),
    /// The "Print digital photos" dialog over the welcome screen.
    PrintImport(Box<print_import::State>, welcome::State),
    Analysis(analysis::State),
    RollGrid(Box<roll_grid::State>),
    FrameView(Box<frame_view::State>),
    SessionGrid(Box<session_grid::State>),
    PrintView(Box<print_view::State>),
}

/// The page that the settings dialog shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum SettingsPage {
    #[default]
    Settings,
    /// "Manage presets".
    Presets,
    /// "About Inverso".
    About,
}

/// State of the app window.
#[derive(Debug)]
pub struct State {
    screen: Screen,
    /// The app settings dialog is open over the screen.
    settings_open: bool,
    settings: Settings,
    /// `None` if the system has no config folder: then settings are not saved.
    settings_path: Option<PathBuf>,
    /// The cameras, lenses, films, and labs that the metadata form suggests.
    presets: Presets,
    /// `None` if the system has no config folder: then the library is not saved.
    presets_path: Option<PathBuf>,
    /// The page of the settings dialog while it is open.
    settings_page: SettingsPage,
    /// The export dialog over the grid; `None` while it is closed.
    export: Option<export::State>,
    /// The export presets of the user.
    export_presets: ExportPresets,
    /// `None` if the system has no config folder: then the presets are not saved.
    export_presets_path: Option<PathBuf>,
    /// Last non-fatal error, shown in a banner until the user dismisses it.
    error: Option<String>,
    /// A message about the opened session, shown in a banner until the user
    /// dismisses it or closes the session.
    notice: Option<String>,
    /// The open roll or session; `None` until the user makes or opens one.
    document: Option<Document>,
    /// The roll settings form of the running analysis, shown again on cancel.
    before_analysis: Option<Box<roll_settings::State>>,
    /// The "Print digital photos" dialog of a new session while its photos
    /// load, shown again on cancel.
    before_loading: Option<Box<print_import::State>>,
    /// The roll grid while the frame view shows, so the selection stays.
    before_frame_view: Option<Box<roll_grid::State>>,
    /// The session grid while the print view shows, so the selection stays.
    before_print_view: Option<Box<session_grid::State>>,
    /// Thumbnails of the open roll or session, by index. A stale thumbnail stays
    /// until its new render is ready.
    thumbnails: HashMap<usize, image::Handle>,
    /// Images whose thumbnail is older than the open document: the edit generation
    /// of the last change of each.
    stale: HashMap<usize, u64>,
    /// Increases with each edit. Only the last edit of a quick series
    /// starts the thumbnail render.
    edit_generation: u64,
    /// Stops the running thumbnail render when a newer one starts.
    rerender_cancel: Arc<AtomicBool>,
    /// Stops the running measurement of the lens and drops its result.
    lens_cancel: Arc<AtomicBool>,
    /// Undo and redo of the edits of the open roll.
    history: History<Command>,
    /// Undo and redo of the edits of the open session.
    session_history: History<SessionCommand>,
    /// Overrides that "Copy settings" copied from a frame of a roll.
    clipboard: Option<FrameOverrides>,
    /// Changes that "Copy settings" copied from a photo of a session.
    print_clipboard: Option<PrintOverrides>,
    /// Keeps the measured exposure of each photo, so a new thumbnail does not
    /// measure it again.
    session_engine: SessionEngine,
    /// The thumbnail inputs of the open roll. All engines of the roll share
    /// them, so an edit renders the thumbnails without a new decode.
    thumbnail_cache: ThumbnailCache,
    /// Frames that failed in the last analysis: index and error text.
    frame_errors: Vec<(usize, String)>,
    /// Size of the window in logical pixels. The roll grid fits its columns
    /// to the width, and the settings keep the size for the next start.
    window_size: Size,
    /// The open document has changes that are not in its file.
    unsaved: bool,
    /// Increases with each change of the roll. Only the auto-save of the
    /// last change writes the file, so a series of changes gives one save.
    save_generation: u64,
    /// The backend for the GPU setting and its message; `None` while the
    /// app looks for the GPU.
    gpu: Option<(Backend, Option<GpuNotice>)>,
    /// The window renderer is `wgpu`, so the frame view can draw on the GPU.
    /// `false` until the renderer probe reports, and for `tiny-skia`.
    wgpu_renderer: bool,
}

/// Events of the app.
#[derive(Debug, Clone)]
pub enum Message {
    Welcome(welcome::Message),
    RollSettings(roll_settings::Message),
    PrintImport(print_import::Message),
    Analysis(analysis::Message),
    RollGrid(roll_grid::Message),
    FrameView(frame_view::Message),
    SessionGrid(session_grid::Message),
    PrintView(print_view::Message),
    Settings(settings::Message),
    Presets(presets::Message),
    About(about::Message),
    Export(export::Message),
    FileDropped(PathBuf),
    WindowResized(Size),
    ErrorDismissed,
    NoticeDismissed,
    /// Save the open roll or session now (Ctrl/Cmd+S).
    Save,
    /// The auto-save delay after the change with this generation ended.
    AutoSave(u64),
    /// The user asked to close the window.
    CloseRequested,
    /// The answer to the "changes not saved" dialog before `Leave`.
    UnsavedAnswered(Leave, SaveChoice),
    /// Ctrl/Cmd+C: copy the settings of the frame on screen or of the
    /// selected frame.
    Copy,
    /// Ctrl/Cmd+V: paste the copied settings.
    Paste,
    /// Ctrl/Cmd+L or Ctrl/Cmd+R: turn the frame on screen or the
    /// selected frames.
    Orient(Turn),
    /// Ctrl/Cmd+Z.
    Undo,
    /// Ctrl/Cmd+Shift+Z or Ctrl/Cmd+Y.
    Redo,
    /// The answer to an "Apply to roll" question: the frame, the command
    /// to make, and `true` for yes.
    ApplyToRollAnswered(usize, BuildCommand, bool),
    /// The render delay after the edit with this generation ended.
    RenderStale(u64),
    ThumbnailRendered(analysis::Rerendered),
    /// The measurement of the lens with this cancel flag ended.
    LensMeasured(Arc<AtomicBool>, Result<ColorShift, String>),
    /// The backend selection for this GPU mode ended.
    GpuSelected(GpuMode, Backend, Option<GpuNotice>),
    /// The window renderer is known: `true` for `wgpu`, `false` for the
    /// software renderer.
    RendererDetected(bool),
}

/// A step that closes the open document: its unsaved changes are lost after it.
#[derive(Debug, Clone)]
pub enum Leave {
    CloseDocument,
    OpenProject(PathBuf),
    Analyze(Box<Project>),
    LoadSession(Box<SessionProject>),
    Exit,
}

/// Answer to the "changes not saved" dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveChoice {
    Save,
    Discard,
    Cancel,
}

impl State {
    /// Loads the app settings and gives the path of their file. The window
    /// needs them before the app starts, for its size.
    pub fn load_settings() -> (Settings, Option<PathBuf>) {
        let settings_path = Settings::default_path();
        if settings_path.is_none() {
            tracing::warn!("no config folder: settings are not loaded or saved");
        }
        let settings = settings_path
            .as_deref()
            .map(Settings::load)
            .unwrap_or_default();
        (settings, settings_path)
    }

    /// Makes the start state and starts a roll import with `file` if there
    /// is one.
    pub fn boot(
        settings: Settings,
        settings_path: Option<PathBuf>,
        file: Option<PathBuf>,
    ) -> (Self, Task<Message>) {
        let mut state = Self::new(settings, settings_path);
        state.presets_path = Presets::default_path();
        state.presets = state
            .presets_path
            .as_deref()
            .map(Presets::load)
            .unwrap_or_default();
        state.apply_presets();
        state.export_presets_path = ExportPresets::default_path();
        state.export_presets = state
            .export_presets_path
            .as_deref()
            .map(ExportPresets::load)
            .unwrap_or_default();
        let recent = match &state.screen {
            Screen::Welcome(welcome) => welcome.load_details().map(Message::Welcome),
            _ => Task::none(),
        };
        let task = file.map_or_else(Task::none, |file| state.import_dropped(file));
        let gpu = state.select_gpu();
        (state, Task::batch([recent, task, gpu]))
    }

    /// Makes the state on the welcome screen.
    pub fn new(settings: Settings, settings_path: Option<PathBuf>) -> Self {
        let window_size = settings.window_size.map_or(DEFAULT_WINDOW_SIZE, Size::from);
        let mut state = Self {
            screen: Screen::Welcome(welcome::State::new(settings.recent_projects.clone())),
            settings_open: false,
            settings,
            settings_path,
            presets: Presets::default(),
            presets_path: None,
            settings_page: SettingsPage::default(),
            export: None,
            export_presets: ExportPresets::default(),
            export_presets_path: None,
            error: None,
            notice: None,
            document: None,
            before_analysis: None,
            before_loading: None,
            before_frame_view: None,
            before_print_view: None,
            thumbnails: HashMap::new(),
            stale: HashMap::new(),
            edit_generation: 0,
            rerender_cancel: Arc::default(),
            lens_cancel: Arc::default(),
            history: History::default(),
            session_history: History::default(),
            clipboard: None,
            print_clipboard: None,
            session_engine: SessionEngine::default(),
            thumbnail_cache: ThumbnailCache::default(),
            frame_errors: Vec::new(),
            window_size,
            unsaved: false,
            save_generation: 0,
            gpu: None,
            wgpu_renderer: false,
        };
        state.apply_default_folder();
        state
    }

    /// The screen that the window shows now.
    pub fn destination(&self) -> Destination {
        match self.screen {
            Screen::Welcome(_) => Destination::Welcome,
            Screen::RollSettings(..) => Destination::RollSettings,
            Screen::PrintImport(..) => Destination::PrintImport,
            Screen::Analysis(_) => Destination::Analysis,
            Screen::RollGrid(_) => Destination::RollGrid,
            Screen::FrameView(_) => Destination::FrameView,
            Screen::SessionGrid(_) => Destination::SessionGrid,
            Screen::PrintView(_) => Destination::PrintView,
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
        amber()
    }

    /// The open roll, `None` also while a session is open.
    pub fn project(&self) -> Option<&Project> {
        match &self.document {
            Some(Document::Roll(project)) => Some(project),
            Some(Document::Session(_)) | None => None,
        }
    }

    /// The open session, `None` also while a roll is open.
    pub fn session(&self) -> Option<&SessionProject> {
        match &self.document {
            Some(Document::Session(project)) => Some(project),
            Some(Document::Roll(_)) | None => None,
        }
    }

    /// The thumbnail of a frame for the current roll parameters.
    pub fn thumbnail(&self, frame: usize) -> Option<&image::Handle> {
        self.thumbnails.get(&frame)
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
            // The load of the recent projects can end while a dialog is open
            // over the start screen.
            (
                Screen::RollSettings(_, welcome) | Screen::PrintImport(_, welcome),
                Message::Welcome(message @ welcome::Message::DetailsLoaded(..)),
            ) => welcome.update(message).map(Message::Welcome),
            (Screen::RollSettings(screen, _), Message::RollSettings(message)) => {
                screen.update(message).map(Message::RollSettings)
            }
            (Screen::PrintImport(screen, _), Message::PrintImport(message)) => {
                screen.update(message).map(Message::PrintImport)
            }
            (Screen::SessionGrid(screen), Message::SessionGrid(message)) => {
                screen.update(message).map(Message::SessionGrid)
            }
            (Screen::PrintView(screen), Message::PrintView(message)) => {
                screen.update(message).map(Message::PrintView)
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
            (_, Message::Settings(message)) => {
                settings::update(message, &self.settings).map(Message::Settings)
            }
            (_, Message::Presets(presets::Message::Close)) => {
                self.close_presets();
                Action::None
            }
            (_, Message::Presets(message)) => {
                presets::update(message, &mut self.presets);
                Action::None
            }
            (_, Message::About(message)) => about::update(message).map(Message::About),
            (_, Message::Export(message)) => match &mut self.export {
                Some(dialog) => dialog.update(message).map(Message::Export),
                None => Action::None,
            },
            (_, Message::FileDropped(path)) => return self.import_dropped(path),
            (screen, Message::WindowResized(size)) => {
                self.window_size = size;
                match screen {
                    Screen::RollGrid(grid) => {
                        let _ = grid.update(roll_grid::Message::Resized(size.width));
                    }
                    Screen::SessionGrid(grid) => grid.resize(size.width),
                    _ => {}
                }
                Action::None
            }
            (_, Message::GpuSelected(mode, backend, notice)) => {
                self.gpu_selected(mode, backend, notice);
                Action::None
            }
            (screen, Message::RendererDetected(wgpu)) => {
                tracing::info!(wgpu, "window renderer detected");
                self.wgpu_renderer = wgpu;
                match screen {
                    Screen::FrameView(view) => view.set_wgpu_renderer(wgpu),
                    Screen::PrintView(view) => view.set_wgpu_renderer(wgpu),
                    _ => {}
                }
                Action::None
            }
            (_, Message::ErrorDismissed) => {
                self.error = None;
                Action::None
            }
            (_, Message::NoticeDismissed) => {
                self.notice = None;
                Action::None
            }
            (_, Message::Save) => Action::SaveProject,
            (_, Message::CloseRequested) => return self.leave(Leave::Exit),
            (_, Message::UnsavedAnswered(leave, choice)) => {
                return self.unsaved_answered(leave, choice);
            }
            (Screen::RollGrid(_), Message::Copy) => {
                return self.update(Message::RollGrid(roll_grid::Message::CopySettings));
            }
            (Screen::RollGrid(_), Message::Paste) => {
                return self.update(Message::RollGrid(roll_grid::Message::PasteSettings));
            }
            (Screen::SessionGrid(_), Message::Copy) => {
                return self.update(Message::SessionGrid(session_grid::Message::CopySettings));
            }
            (Screen::SessionGrid(_), Message::Paste) => {
                return self.update(Message::SessionGrid(session_grid::Message::PasteSettings));
            }
            (Screen::SessionGrid(_), Message::Orient(turn)) => {
                return self.update(Message::SessionGrid(session_grid::Message::Orient(turn)));
            }
            (Screen::PrintView(_), Message::Copy) => {
                return self.update(Message::PrintView(print_view::Message::CopySettings));
            }
            (Screen::PrintView(_), Message::Paste) => {
                return self.update(Message::PrintView(print_view::Message::PasteSettings));
            }
            (Screen::FrameView(_), Message::Copy) => {
                return self.update(Message::FrameView(frame_view::Message::CopySettings));
            }
            (Screen::FrameView(_), Message::Paste) => {
                return self.update(Message::FrameView(frame_view::Message::PasteSettings));
            }
            (Screen::RollGrid(_), Message::Orient(turn)) => {
                return self.update(Message::RollGrid(roll_grid::Message::Orient(turn)));
            }
            (Screen::PrintView(_), Message::Orient(turn)) => {
                return self.update(Message::PrintView(print_view::Message::Orient(turn)));
            }
            (Screen::FrameView(_), Message::Orient(turn)) => {
                return self.update(Message::FrameView(frame_view::Message::Orient(turn)));
            }
            (Screen::SessionGrid(_) | Screen::PrintView(_), Message::Undo) => {
                return self.edit_session(History::undo);
            }
            (Screen::SessionGrid(_) | Screen::PrintView(_), Message::Redo) => {
                return self.edit_session(History::redo);
            }
            (_, Message::Undo) => return self.edit(History::undo),
            (_, Message::Redo) => return self.edit(History::redo),
            (_, Message::ApplyToRollAnswered(frame, build, yes)) => {
                if !yes {
                    return Task::none();
                }
                return self.edit(|history, roll| {
                    let command = build(roll, frame)?;
                    history.apply(roll, command)
                });
            }
            (_, Message::RenderStale(generation)) => {
                // The end of a drag of a session value starts the render.
                if generation != self.edit_generation || self.session_history.is_dragging() {
                    return Task::none();
                }
                return self.rerender_stale();
            }
            (_, Message::ThumbnailRendered(rendered)) => {
                self.thumbnail_rendered(rendered);
                Action::None
            }
            (_, Message::LensMeasured(cancel, result)) => {
                return self.lens_measured(&cancel, result);
            }
            (_, Message::AutoSave(generation)) => {
                if generation == self.save_generation {
                    self.auto_save();
                }
                Action::None
            }
            // A background task can finish after the user left its screen.
            (_, message) => {
                tracing::debug!(?message, "message for a screen that is not shown");
                Action::None
            }
        };
        let task = self.perform(action);
        self.sync_can_paste();
        task
    }

    pub fn view(&self) -> Element<'_, Message> {
        stack![self.content(), renderer_probe(Message::RendererDetected)].into()
    }

    fn content(&self) -> Element<'_, Message> {
        let screen = match &self.screen {
            Screen::Welcome(screen) => screen.view().map(Message::Welcome),
            // A click outside does not close the dialog, so the imported scans stay.
            Screen::RollSettings(screen, welcome) => theme::modal(
                welcome.view().map(Message::Welcome),
                screen.view().map(Message::RollSettings),
                None,
            ),
            Screen::PrintImport(screen, welcome) => theme::modal(
                welcome.view().map(Message::Welcome),
                screen.view().map(Message::PrintImport),
                None,
            ),
            Screen::Analysis(screen) => screen.view().map(Message::Analysis),
            Screen::RollGrid(screen) => screen.view().map(Message::RollGrid),
            Screen::FrameView(screen) => screen.view().map(Message::FrameView),
            Screen::SessionGrid(screen) => screen.view().map(Message::SessionGrid),
            Screen::PrintView(screen) => screen.view().map(Message::PrintView),
        };
        let error = self
            .error
            .as_deref()
            .map(|error| banner(error, container::danger, Message::ErrorDismissed));
        let notice = self
            .notice
            .as_deref()
            .map(|notice| banner(notice, container::warning, Message::NoticeDismissed));
        let screen = column![error, notice, screen].into();
        // A click outside does not close the export dialog, so its typed values stay.
        if let Some(dialog) = &self.export {
            return theme::modal(screen, dialog.view().map(Message::Export), None);
        }
        if !self.settings_open {
            return screen;
        }
        match self.settings_page {
            SettingsPage::Settings => {
                let dialog = settings::view(
                    &self.settings,
                    self.settings_path.as_deref(),
                    self.gpu_status(),
                );
                theme::modal(
                    screen,
                    dialog.map(Message::Settings),
                    Some(Message::Settings(settings::Message::Close)),
                )
            }
            SettingsPage::Presets => theme::modal(
                screen,
                presets::view(&self.presets).map(Message::Presets),
                Some(Message::Presets(presets::Message::Close)),
            ),
            SettingsPage::About => theme::modal(
                screen,
                about::view().map(Message::About),
                Some(Message::About(about::Message::Close)),
            ),
        }
    }

    pub fn subscription(&self) -> Subscription<Message> {
        // The dialog takes the keys: the screen behind it gets none.
        let (screen_keys, edit_keys) = if self.export.is_some() {
            (event::listen_with(export_key), Subscription::none())
        } else if self.settings_open {
            let keys = match self.settings_page {
                SettingsPage::Settings => dialog_key,
                SettingsPage::Presets => presets_key,
                SettingsPage::About => about_key,
            };
            (event::listen_with(keys), Subscription::none())
        } else {
            (self.screen_keys(), self.edit_keys())
        };
        let animation = match &self.screen {
            Screen::RollGrid(grid) => grid.subscription().map(Message::RollGrid),
            _ => Subscription::none(),
        };
        Subscription::batch([
            animation,
            event::listen_with(|event, _status, _window| match event {
                Event::Window(window::Event::FileDropped(path)) => Some(Message::FileDropped(path)),
                Event::Window(window::Event::CloseRequested) => Some(Message::CloseRequested),
                Event::Window(
                    window::Event::Opened { size, .. } | window::Event::Resized(size),
                ) => Some(Message::WindowResized(size)),
                Event::Keyboard(keyboard::Event::KeyPressed {
                    key: Key::Character(key),
                    modifiers,
                    ..
                }) if modifiers.command() && key.as_str() == "s" => Some(Message::Save),
                _ => None,
            }),
            screen_keys,
            edit_keys,
        ])
    }

    /// The keys of the screen.
    fn screen_keys(&self) -> Subscription<Message> {
        match self.screen {
            Screen::RollGrid(_) => keyboard::listen()
                .map(|event| Message::RollGrid(roll_grid::Message::Keyboard(event))),
            Screen::FrameView(_) => keyboard::listen()
                .map(|event| Message::FrameView(frame_view::Message::Keyboard(event))),
            Screen::SessionGrid(_) => keyboard::listen()
                .map(|event| Message::SessionGrid(session_grid::Message::Keyboard(event))),
            Screen::PrintView(_) => keyboard::listen()
                .map(|event| Message::PrintView(print_view::Message::Keyboard(event))),
            Screen::RollSettings(..) => event::listen_with(|event, _status, _window| {
                is_escape(&event).then_some(Message::RollSettings(roll_settings::Message::Back))
            }),
            Screen::PrintImport(..) => event::listen_with(|event, _status, _window| {
                is_escape(&event).then_some(Message::PrintImport(print_import::Message::Back))
            }),
            _ => Subscription::none(),
        }
    }

    /// The edit shortcuts, on the screens that edit the roll or the session.
    fn edit_keys(&self) -> Subscription<Message> {
        match self.screen {
            // The metadata dialog of the grid takes the keys for its text fields.
            Screen::RollGrid(ref grid) if grid.is_editing_metadata() => Subscription::none(),
            Screen::RollGrid(_)
            | Screen::FrameView(_)
            | Screen::SessionGrid(_)
            | Screen::PrintView(_) => event::listen_with(edit_key),
            _ => Subscription::none(),
        }
    }

    fn perform(&mut self, action: Action<Message>) -> Task<Message> {
        match action {
            Action::None => {}
            Action::Navigate(destination) => {
                // A slider that the keyboard moved sends no release.
                let rerender = self.end_drag();
                return Task::batch([rerender, self.navigate(destination)]);
            }
            Action::Back => {
                self.settings_open = false;
                self.export = None;
            }
            Action::Run(task) => return task,
            Action::Error(error) => self.error = Some(error),
            Action::SaveSettings(settings) => {
                let gpu_changed = settings.gpu != self.settings.gpu;
                self.save_settings(settings);
                if gpu_changed {
                    return self.select_gpu();
                }
            }
            Action::ForgetRecentProject(file) => {
                let mut settings = self.settings.clone();
                settings.recent_projects.retain(|recent| *recent != file);
                self.save_settings(settings);
            }
            Action::Analyze(project) => {
                self.remember_metadata(&project.roll.metadata);
                return self.leave(Leave::Analyze(project));
            }
            Action::CloseDocument => return self.leave(Leave::CloseDocument),
            Action::Analyzed(analyzed) => {
                let save = self.finish_analysis(*analyzed);
                return Task::batch([save, self.navigate(Destination::RollGrid)]);
            }
            Action::LoadSession(project) => return self.leave(Leave::LoadSession(project)),
            Action::SessionLoaded(thumbnails) => return self.show_session(*thumbnails),
            Action::OpenFrame(index) => return self.open_image(index),
            Action::OpenProject(file) => return self.leave(Leave::OpenProject(file)),
            Action::SaveProject => self.save_project(),
            Action::StartExport(last, task) => {
                return Task::batch([task, self.remember_export(last)]);
            }
            Action::SaveExportPresets(presets) => self.save_export_presets(presets),
            Action::Edit(command) => {
                return self.edit(|history, roll| history.apply(roll, command));
            }
            Action::Drag(command) => {
                return self.edit(|history, roll| history.drag(roll, command));
            }
            Action::DragEnd => return self.end_drag(),
            Action::SetSessionValues(values) => {
                return self.edit_session(|history, session| {
                    let command = SessionCommand::set(session, &values);
                    history.apply(session, command)
                });
            }
            Action::DragSessionValues(values) => {
                return self.edit_session(|history, session| {
                    let command = SessionCommand::set(session, &values);
                    history.drag(session, command)
                });
            }
            Action::EditSession(command) => {
                return self.edit_session(|history, session| history.apply(session, command));
            }
            Action::DragSession(command) => {
                return self.edit_session(|history, session| history.drag(session, command));
            }
            Action::MeasureLens => return self.measure_lens(),
            Action::SetFringeRemoval(value) => {
                return self.edit(|history, roll| {
                    let command = Command::set_fringe_removal(roll, value);
                    history.apply(roll, command)
                });
            }
            Action::DragFringeRemoval(value) => {
                return self.edit(|history, roll| {
                    let command = Command::set_fringe_removal(roll, value);
                    history.drag(roll, command)
                });
            }
            Action::CopySettings(index) => self.copy_settings(index),
            Action::PasteSettings(images) => return self.paste_settings(images),
            Action::ResetFrames(images) => {
                return self.edit_images(
                    |roll| Command::reset(roll, images.iter().copied()),
                    |session| SessionCommand::reset(session, images.iter().copied()),
                );
            }
            Action::Orient(images, turn) => {
                let edit = self.edit_images(
                    |roll| Command::orient(roll, images.iter().copied(), turn),
                    |session| SessionCommand::orient(session, images.iter().copied(), turn),
                );
                self.turn_previews(&images, turn);
                return edit;
            }
            Action::ApplyToRoll {
                frame,
                build,
                question,
            } => {
                return Task::perform(ask_apply_to_roll(question), move |yes| {
                    Message::ApplyToRollAnswered(frame, build, yes)
                });
            }
        }
        Task::none()
    }

    /// Copies the changes of the frame or the photo at `index`.
    fn copy_settings(&mut self, index: usize) {
        match &self.document {
            Some(Document::Roll(project)) => {
                let frame = project.roll.frames.get(index);
                self.clipboard = frame.map(|frame| frame.overrides.clone());
            }
            Some(Document::Session(project)) => {
                let photo = project.session.photos.get(index);
                self.print_clipboard = photo.map(|photo| photo.overrides.clone());
            }
            None => {}
        }
    }

    /// Pastes the copied changes to the frames or the photos at `images`.
    fn paste_settings(&mut self, images: Vec<usize>) -> Task<Message> {
        let copied = self.clipboard.clone();
        let copied_print = self.print_clipboard.clone();
        match &self.document {
            Some(Document::Roll(_)) => self.edit(|history, roll| {
                let command = Command::paste(roll, images, &copied?);
                history.apply(roll, command)
            }),
            Some(Document::Session(_)) => self.edit_session(|history, session| {
                let command = SessionCommand::paste(session, images, &copied_print?);
                history.apply(session, command)
            }),
            None => Task::none(),
        }
    }

    /// Applies the command for the open document as one undo step.
    fn edit_images(
        &mut self,
        for_roll: impl FnOnce(&Roll) -> Command,
        for_session: impl FnOnce(&PrintSession) -> SessionCommand,
    ) -> Task<Message> {
        match &self.document {
            Some(Document::Roll(_)) => self.edit(|history, roll| {
                let command = for_roll(roll);
                history.apply(roll, command)
            }),
            Some(Document::Session(_)) => self.edit_session(|history, session| {
                let command = for_session(session);
                history.apply(session, command)
            }),
            None => Task::none(),
        }
    }

    /// Keeps `project` and runs its analysis. The roll settings form is kept
    /// for a cancel.
    fn start_analysis(&mut self, project: Project) -> Task<Message> {
        self.lens_cancel.store(true, Ordering::Relaxed);
        self.release_thumbnail_inputs();
        let (screen, task) = analysis::State::start(project.roll.clone(), self.engine());
        self.document = Some(Document::Roll(project));
        self.before_loading = None;
        self.history.clear();
        self.unsaved = false;
        let previous = std::mem::replace(&mut self.screen, Screen::Analysis(screen));
        self.before_analysis = match previous {
            Screen::RollSettings(form, _) => Some(form),
            _ => None,
        };
        task.map(Message::Analysis)
    }

    /// Keeps the new session `project` and loads its photos. The dialog is kept
    /// for a cancel.
    fn start_session(&mut self, project: SessionProject) -> Task<Message> {
        self.release_thumbnail_inputs();
        let load =
            analysis::State::import_photos(project.session.clone(), self.session_engine.clone());
        let (previous, task) = self.keep_session(project, load);
        self.before_loading = match previous {
            Screen::PrintImport(form, _) => Some(form),
            _ => None,
        };
        task
    }

    /// Keeps the session from the file `file` and loads its photos. Shows a
    /// message if another version of the print engine made the file.
    fn open_session(&mut self, loaded: LoadedSession, file: PathBuf) -> Task<Message> {
        let LoadedSession {
            session,
            other_engine,
        } = loaded;
        self.notice = other_engine.map(|other| {
            format!(
                "The colors can change: this session was made with {other}, and Inverso now \
                 uses {PRINT_ENGINE}. The next save writes the present version."
            )
        });
        self.release_thumbnail_inputs();
        let load = analysis::State::open_session(session.clone(), self.session_engine.clone());
        self.before_loading = None;
        let (_, task) = self.keep_session(SessionProject { session, file }, load);
        task
    }

    /// Makes `project` the open document and shows its photo `load`. Returns
    /// the screen before it and the task of the load.
    fn keep_session(
        &mut self,
        project: SessionProject,
        load: (analysis::State, Task<analysis::Message>),
    ) -> (Screen, Task<Message>) {
        let (screen, task) = load;
        self.clear_roll();
        self.document = Some(Document::Session(project));
        self.unsaved = false;
        let previous = std::mem::replace(&mut self.screen, Screen::Analysis(screen));
        (previous, task.map(Message::Analysis))
    }

    /// Stops the background work of the open roll and drops what the app
    /// keeps for it.
    fn clear_roll(&mut self) {
        self.lens_cancel.store(true, Ordering::Relaxed);
        self.rerender_cancel.store(true, Ordering::Relaxed);
        self.history.clear();
        self.session_history.clear();
        self.stale.clear();
        self.thumbnails.clear();
        self.frame_errors.clear();
        self.before_analysis = None;
        self.before_frame_view = None;
        self.before_print_view = None;
    }

    /// Frees the thumbnail inputs of the open roll or session when it closes, or
    /// before the next one loads. It also stops their render and drops the stale
    /// marks: a late render would decode the images of a closed document.
    fn release_thumbnail_inputs(&mut self) {
        self.rerender_cancel.store(true, Ordering::Relaxed);
        self.stale.clear();
        self.thumbnail_cache = ThumbnailCache::default();
        self.session_engine.release_thumbnails();
    }

    /// Shows the grid of the open session with its loaded photos. Returns the
    /// auto-save task if the session is new.
    fn show_session(&mut self, thumbnails: analysis::Thumbnails) -> Task<Message> {
        self.before_loading = None;
        let Some(Document::Session(project)) = &self.document else {
            tracing::warn!("the session grid opens only with an open session");
            return Task::none();
        };
        let is_new = !project.file.exists();
        self.thumbnails = thumbnails.ready.iter().cloned().collect();
        let grid = session_grid::State::new(project, thumbnails, self.window_size.width);
        self.screen = Screen::SessionGrid(Box::new(grid));
        if is_new {
            return self.document_changed();
        }
        Task::none()
    }

    /// Keeps the analyzed roll, its new thumbnails, and its frame errors.
    /// Returns the auto-save task if the roll changed.
    fn finish_analysis(&mut self, analyzed: analysis::Analyzed) -> Task<Message> {
        self.before_analysis = None;
        self.before_frame_view = None;
        self.rerender_cancel.store(true, Ordering::Relaxed);
        self.stale.clear();
        self.thumbnails = analyzed.thumbnails.into_iter().collect();
        self.frame_errors = analyzed.failures;
        let Some(Document::Roll(project)) = &mut self.document else {
            return Task::none();
        };
        // An opened project gives back the same roll: nothing to save.
        if project.roll == analyzed.roll {
            return Task::none();
        }
        project.roll = analyzed.roll;
        self.document_changed()
    }

    /// Opens the roll or the session in the project file `file`.
    fn open_project(&mut self, file: PathBuf) -> Task<Message> {
        let opened = file_kind(&file).and_then(|kind| match kind {
            FileKind::Roll => inverso_project::load(&file).map(|roll| {
                self.open_roll(Project {
                    roll,
                    file: file.clone(),
                })
            }),
            FileKind::Session => {
                load_session(&file).map(|loaded| self.open_session(loaded, file.clone()))
            }
        });
        match opened {
            Ok(task) => {
                self.add_recent_project(&file);
                task
            }
            Err(error) => {
                let message = error_text(error);
                tracing::error!("{message}");
                self.error = Some(message);
                Task::none()
            }
        }
    }

    /// Keeps the roll `project` from a file. An analyzed roll only gets its
    /// thumbnails; a roll without analysis is analyzed.
    fn open_roll(&mut self, project: Project) -> Task<Message> {
        self.notice = None;
        if project.roll.negative.is_none() {
            return self.start_analysis(project);
        }
        self.lens_cancel.store(true, Ordering::Relaxed);
        self.release_thumbnail_inputs();
        let (screen, task) = analysis::State::open(project.roll.clone(), self.engine());
        self.document = Some(Document::Roll(project));
        self.before_loading = None;
        self.history.clear();
        self.unsaved = false;
        self.screen = Screen::Analysis(screen);
        self.before_analysis = None;
        task.map(Message::Analysis)
    }

    /// Runs `change` on the history and the open roll. `change` gives the
    /// frames that it changed, or `None` if nothing changed. The frame view
    /// renders again at once; the thumbnails render after
    /// [`RERENDER_DELAY`] without edits. The thumbnails have no fringe
    /// removal, so its change does not render them.
    fn edit(
        &mut self,
        change: impl FnOnce(&mut History<Command>, &mut Roll) -> Option<Vec<usize>>,
    ) -> Task<Message> {
        let Some(Document::Roll(project)) = &mut self.document else {
            return Task::none();
        };
        let old_fringe_removal = project.roll.fringe_removal;
        let Some(affected) = change(&mut self.history, &mut project.roll) else {
            return Task::none();
        };
        let fringe_removal = project.roll.fringe_removal;
        for grid in grids(&mut self.screen, &mut self.before_frame_view) {
            grid.set_metadata(&project.roll.metadata);
            grid.set_fringe_removal(fringe_removal);
        }
        // A metadata change has no affected frames: save it, render nothing.
        if affected.is_empty() {
            let metadata = project.roll.metadata.clone();
            self.remember_metadata(&metadata);
            return self.document_changed();
        }
        for &index in &affected {
            let Some(frame) = project.roll.frames.get(index) else {
                continue;
            };
            for grid in grids(&mut self.screen, &mut self.before_frame_view) {
                grid.update_check(index, frame);
            }
        }
        let preview = match &mut self.screen {
            Screen::FrameView(view) => view
                .set_roll(project.roll.clone(), &affected)
                .map(Message::FrameView),
            _ => Task::none(),
        };
        if fringe_removal != old_fringe_removal {
            return Task::batch([preview, self.document_changed()]);
        }
        let rerender = self.mark_stale(&affected);
        Task::batch([preview, rerender, self.document_changed()])
    }

    /// Runs `change` on the history and the open session, as [`Self::edit`]
    /// does for a roll.
    fn edit_session(
        &mut self,
        change: impl FnOnce(&mut History<SessionCommand>, &mut PrintSession) -> Option<Vec<usize>>,
    ) -> Task<Message> {
        let Some(Document::Session(project)) = &mut self.document else {
            return Task::none();
        };
        let Some(affected) = change(&mut self.session_history, &mut project.session) else {
            return Task::none();
        };
        for grid in session_grids(&mut self.screen, &mut self.before_print_view) {
            grid.set_session(&project.session);
        }
        let preview = match &mut self.screen {
            Screen::PrintView(view) => view
                .set_session(
                    &project.session,
                    &affected,
                    self.session_history.is_dragging(),
                )
                .map(Message::PrintView),
            _ => Task::none(),
        };
        let rerender = self.mark_stale(&affected);
        Task::batch([preview, rerender, self.document_changed()])
    }

    /// Ends the drag of a slider or a handle. The thumbnails of a session wait
    /// for this.
    fn end_drag(&mut self) -> Task<Message> {
        self.history.end_drag();
        if !self.session_history.is_dragging() {
            return Task::none();
        }
        self.session_history.end_drag();
        let preview = match &mut self.screen {
            Screen::PrintView(view) => view.end_drag().map(Message::PrintView),
            _ => Task::none(),
        };
        Task::batch([preview, self.schedule_rerender()])
    }

    /// Marks the thumbnails of `images` as older than the document and renders
    /// them after a delay.
    fn mark_stale(&mut self, images: &[usize]) -> Task<Message> {
        if images.is_empty() {
            return Task::none();
        }
        let rerender = self.schedule_rerender();
        let generation = self.edit_generation;
        self.stale
            .extend(images.iter().map(|&image| (image, generation)));
        rerender
    }

    /// Renders the stale thumbnails after [`RERENDER_DELAY`] without edits.
    fn schedule_rerender(&mut self) -> Task<Message> {
        self.edit_generation += 1;
        let generation = self.edit_generation;
        Task::future(delay(RERENDER_DELAY)).map(move |()| Message::RenderStale(generation))
    }

    /// Measures the color shift of the scanning lens on its own thread,
    /// because it decodes several scans.
    fn measure_lens(&mut self) -> Task<Message> {
        let Some(Document::Roll(project)) = &self.document else {
            return Task::none();
        };
        self.lens_cancel.store(true, Ordering::Relaxed);
        self.lens_cancel = Arc::default();
        let cancel = Arc::clone(&self.lens_cancel);
        let (roll, engine) = (project.roll.clone(), self.engine());
        let measurement = on_thread({
            let cancel = Arc::clone(&cancel);
            move || {
                engine
                    .measure_color_shift(&roll, &cancel)
                    .map_err(error_text)
            }
        });
        Task::perform(measurement, move |result| {
            let result = result.unwrap_or_else(|_| Err("the measurement stopped".to_owned()));
            Message::LensMeasured(Arc::clone(&cancel), result)
        })
    }

    /// Turns on the color fringe removal with the measured shift, or shows
    /// the error. A result for a roll that is not open now is dropped: its
    /// `cancel` flag is set.
    fn lens_measured(
        &mut self,
        cancel: &AtomicBool,
        result: Result<ColorShift, String>,
    ) -> Task<Message> {
        if cancel.load(Ordering::Relaxed) {
            return Task::none();
        }
        for grid in grids(&mut self.screen, &mut self.before_frame_view) {
            grid.end_lens_measurement();
        }
        match result {
            Ok(shift) => self.edit(|history, roll| {
                // A redo during the measurement can bring back an older setting.
                if roll.fringe_removal.is_some() {
                    return None;
                }
                let command = Command::set_fringe_removal(roll, FringeRemoval::new(shift));
                history.apply(roll, command)
            }),
            Err(error) => {
                let message = format!("cannot measure the lens: {error}");
                tracing::error!("{message}");
                self.error = Some(message);
                Task::none()
            }
        }
    }

    /// Turns the paste buttons of the screens on when settings were copied.
    fn sync_can_paste(&mut self) {
        let can_paste = self.clipboard.is_some();
        for grid in grids(&mut self.screen, &mut self.before_frame_view) {
            grid.set_can_paste(can_paste);
        }
        if let Screen::FrameView(view) = &mut self.screen {
            view.set_can_paste(can_paste);
        }
        let can_paste = self.print_clipboard.is_some();
        for grid in session_grids(&mut self.screen, &mut self.before_print_view) {
            grid.set_can_paste(can_paste);
        }
        if let Screen::PrintView(view) = &mut self.screen {
            view.set_can_paste(can_paste);
        }
    }

    /// Renders the stale thumbnails again. A render that still runs stops.
    fn rerender_stale(&mut self) -> Task<Message> {
        let Some(document) = &self.document else {
            return Task::none();
        };
        self.rerender_cancel.store(true, Ordering::Relaxed);
        self.rerender_cancel = Arc::default();
        let cancel = Arc::clone(&self.rerender_cancel);
        let mut images: Vec<(usize, u64)> = self.stale.iter().map(|(&i, &g)| (i, g)).collect();
        images.sort_unstable();
        match document {
            Document::Roll(project) => {
                let roll = project.roll.clone();
                let stream = analysis::rerender_thumbnails(roll, images, self.engine(), cancel);
                Task::run(stream, Message::ThumbnailRendered)
            }
            Document::Session(project) => {
                let (session, engine) = (project.session.clone(), self.session_engine.clone());
                let stream = analysis::rerender_photos(session, images, engine, cancel);
                Task::run(stream, Message::ThumbnailRendered)
            }
        }
    }

    /// Shows a new thumbnail. The frame stays stale if it changed again
    /// after the render started.
    fn thumbnail_rendered(&mut self, (frame, generation, result): analysis::Rerendered) {
        // A late result of a stopped render: the thumbnail on screen is newer, or
        // it belongs to another document.
        if !self.stale.contains_key(&frame) {
            return;
        }
        let thumbnail = match result {
            Ok(thumbnail) => thumbnail,
            Err(error) => {
                tracing::warn!(frame, "thumbnail render failed: {error}");
                return;
            }
        };
        if self.stale.get(&frame) == Some(&generation) {
            self.stale.remove(&frame);
        }
        self.show_thumbnail(frame, thumbnail);
    }

    /// Turns the thumbnails and the preview of `frames` on screen at once,
    /// before their renders: the orientation is the last step of the
    /// engine, so a turned image is the same as a new render.
    fn turn_previews(&mut self, frames: &[usize], turn: Turn) {
        let (mirror, quarter_turns) = turn.on_screen();
        for &frame in frames {
            if let Some(thumbnail) = self.thumbnails.get(&frame) {
                let turned = orient_handle(thumbnail, mirror, quarter_turns);
                self.show_thumbnail(frame, turned);
            }
        }
        if let Screen::FrameView(view) = &mut self.screen {
            view.turn_preview(frames, mirror, quarter_turns);
        }
        if let Screen::PrintView(view) = &mut self.screen {
            view.turn_preview(frames, mirror, quarter_turns);
        }
    }

    /// Shows `thumbnail` for the frame at `frame` on all screens.
    fn show_thumbnail(&mut self, frame: usize, thumbnail: image::Handle) {
        for grid in grids(&mut self.screen, &mut self.before_frame_view) {
            grid.set_thumbnail(frame, thumbnail.clone());
        }
        if let Screen::FrameView(view) = &mut self.screen {
            view.set_thumbnail(frame, thumbnail.clone());
        }
        for grid in session_grids(&mut self.screen, &mut self.before_print_view) {
            grid.set_thumbnail(frame, thumbnail.clone());
        }
        self.thumbnails.insert(frame, thumbnail);
    }

    /// Marks the open document as changed. With auto-save on, it returns a task
    /// that saves it [`AUTO_SAVE_DELAY`] after the last change.
    fn document_changed(&mut self) -> Task<Message> {
        self.unsaved = true;
        if !self.settings.auto_save {
            return Task::none();
        }
        self.save_generation += 1;
        let generation = self.save_generation;
        Task::future(delay(AUTO_SAVE_DELAY)).map(move |()| Message::AutoSave(generation))
    }

    /// Does `leave` when the open document has no unsaved changes. With auto-save
    /// on, it saves them first. If changes stay unsaved (auto-save off or a
    /// failed save), it asks the user before `leave`.
    fn leave(&mut self, leave: Leave) -> Task<Message> {
        self.auto_save();
        if !self.unsaved {
            return self.do_leave(leave);
        }
        let noun = self.document.as_ref().map_or("roll", Document::noun);
        Task::perform(ask_save_changes(noun), move |choice| {
            Message::UnsavedAnswered(leave.clone(), choice)
        })
    }

    fn unsaved_answered(&mut self, leave: Leave, choice: SaveChoice) -> Task<Message> {
        match choice {
            SaveChoice::Save => self.save_project(),
            SaveChoice::Discard => self.unsaved = false,
            SaveChoice::Cancel => return Task::none(),
        }
        // A failed save keeps the changes: the banner shows why.
        if self.unsaved {
            return Task::none();
        }
        self.do_leave(leave)
    }

    fn do_leave(&mut self, leave: Leave) -> Task<Message> {
        match leave {
            Leave::CloseDocument => self.navigate(Destination::Welcome),
            Leave::OpenProject(file) => self.open_project(file),
            Leave::Analyze(project) => self.start_analysis(*project),
            Leave::LoadSession(project) => self.start_session(*project),
            Leave::Exit => {
                self.save_window_size();
                iced::exit()
            }
        }
    }

    /// Saves the changes of the open document now, if auto-save is on.
    fn auto_save(&mut self) {
        if self.unsaved && self.settings.auto_save {
            self.save_project();
        }
    }

    /// Writes the open document to its file. An error shows in the banner and
    /// the document stays unsaved.
    fn save_project(&mut self) {
        let Some(document) = &self.document else {
            return;
        };
        if let Err(error) = document.save() {
            let message = error_text(error);
            tracing::error!("{message}");
            self.error = Some(message);
            return;
        }
        let file = document.file().to_owned();
        tracing::info!(file = %file.display(), "project saved");
        self.unsaved = false;
        self.add_recent_project(&file);
    }

    fn add_recent_project(&mut self, file: &Path) {
        let mut settings = self.settings.clone();
        settings.add_recent_project(file);
        self.save_settings(settings);
    }

    /// Shows the screen or the dialog `destination`. The task loads the recent
    /// projects if the start screen opens.
    fn navigate(&mut self, destination: Destination) -> Task<Message> {
        let mut load = Task::none();
        let next = match destination {
            Destination::Welcome => {
                let (welcome, task) = self.take_welcome();
                load = task;
                Screen::Welcome(welcome)
            }
            Destination::RollSettings => {
                let (welcome, task) = self.take_welcome();
                load = task;
                Screen::RollSettings(self.before_analysis.take().unwrap_or_default(), welcome)
            }
            Destination::PrintImport => {
                let form = self.before_loading.take();
                if form.is_some() {
                    // The load was cancelled, so there is no session to save.
                    self.document = None;
                    self.release_thumbnail_inputs();
                }
                let (welcome, task) = self.take_welcome();
                load = task;
                Screen::PrintImport(form.unwrap_or_default(), welcome)
            }
            Destination::Analysis => Screen::Analysis(analysis::State::default()),
            Destination::RollGrid => match self.before_frame_view.take() {
                Some(mut grid) => {
                    let _ = grid.update(roll_grid::Message::Resized(self.window_size.width));
                    Screen::RollGrid(grid)
                }
                None => {
                    let Some(grid) = self.roll_grid() else {
                        tracing::warn!("the roll grid opens only with an open roll");
                        return Task::none();
                    };
                    Screen::RollGrid(Box::new(grid))
                }
            },
            Destination::FrameView => {
                tracing::warn!("the frame view opens only with a frame of the open roll");
                return Task::none();
            }
            Destination::SessionGrid => {
                let Some(mut grid) = self.before_print_view.take() else {
                    tracing::warn!("the session grid opens only with loaded photos");
                    return Task::none();
                };
                grid.resize(self.window_size.width);
                Screen::SessionGrid(grid)
            }
            Destination::PrintView => {
                tracing::warn!("the print view opens only with a photo of the open session");
                return Task::none();
            }
            Destination::Settings => {
                self.settings_open = true;
                self.settings_page = SettingsPage::Settings;
                return Task::none();
            }
            Destination::Presets => {
                self.settings_page = SettingsPage::Presets;
                return Task::none();
            }
            Destination::About => {
                self.settings_page = SettingsPage::About;
                return Task::none();
            }
            Destination::Export => {
                self.open_export();
                return Task::none();
            }
        };
        self.screen = next;
        self.history.end_drag();
        if destination != Destination::RollGrid {
            // The user left the roll.
            self.lens_cancel.store(true, Ordering::Relaxed);
        }
        self.apply_default_folder();
        self.apply_presets();
        if destination == Destination::Welcome {
            self.notice = None;
            self.before_frame_view = None;
            self.before_print_view = None;
            self.release_thumbnail_inputs();
        }
        load
    }

    /// Takes the start screen out of the current screen, so a dialog that opens
    /// or closes does not load the recent projects again. If the current screen
    /// has none, or its list is old, makes a new one and the task that loads it.
    fn take_welcome(&mut self) -> (welcome::State, Task<Message>) {
        let recent = &self.settings.recent_projects;
        let empty = Screen::Welcome(welcome::State::default());
        match std::mem::replace(&mut self.screen, empty) {
            Screen::Welcome(welcome)
            | Screen::RollSettings(_, welcome)
            | Screen::PrintImport(_, welcome)
                if welcome.has_recent_projects(recent) =>
            {
                (welcome, Task::none())
            }
            _ => {
                let welcome = welcome::State::new(recent.clone());
                let load = welcome.load_details().map(Message::Welcome);
                (welcome, load)
            }
        }
    }

    /// Makes the roll grid of the open roll. The tiles share the cached
    /// thumbnail handles, so the images are not uploaded again.
    /// `None` without an open roll.
    fn roll_grid(&self) -> Option<roll_grid::State> {
        let project = self.project()?;
        let tiles = project
            .roll
            .frames
            .iter()
            .enumerate()
            .map(|(index, frame)| {
                let error = self
                    .frame_errors
                    .iter()
                    .find(|(failed, _)| *failed == index)
                    .map(|(_, error)| error.clone());
                roll_grid::Tile::new(
                    index,
                    project.roll.film,
                    frame,
                    self.thumbnail(index).cloned(),
                    error,
                )
            })
            .collect();
        Some(roll_grid::State::new(
            tiles,
            self.window_size.width,
            self.settings.frames_to_check_first,
            project,
        ))
    }

    /// Opens a dropped project file, or adds a dropped file or folder to the
    /// import of a new roll, or to the import of digital photos while its
    /// dialog is open. The window sends one event for each dropped path.
    fn import_dropped(&mut self, path: PathBuf) -> Task<Message> {
        if is_project_file(&path) {
            return self.leave(Leave::OpenProject(path));
        }
        if self.destination() == Destination::PrintImport {
            let dropped = print_import::Message::Dropped(vec![path]);
            return self.update(Message::PrintImport(dropped));
        }
        let load = if self.destination() == Destination::RollSettings {
            Task::none()
        } else {
            self.navigate(Destination::RollSettings)
        };
        let dropped = roll_settings::Message::Dropped(vec![path]);
        Task::batch([load, self.update(Message::RollSettings(dropped))])
    }

    /// Shows the image at `index` of the open document: a frame in the frame
    /// view, or a photo in the print view. The grid is kept, so "Back" restores
    /// it.
    fn open_image(&mut self, index: usize) -> Task<Message> {
        match &self.document {
            Some(Document::Roll(_)) => self.open_frame(index),
            Some(Document::Session(_)) => self.open_photo(index),
            None => Task::none(),
        }
    }

    fn open_photo(&mut self, photo: usize) -> Task<Message> {
        // A slider that the keyboard moved sends no release.
        let rerender = self.end_drag();
        let Some(Document::Session(project)) = &self.document else {
            return rerender;
        };
        let (screen, task) = print_view::State::open(
            project.session.clone(),
            photo,
            &self.session_engine,
            self.wgpu_renderer,
        );
        let screen = Screen::PrintView(Box::new(screen));
        if let Screen::SessionGrid(grid) = std::mem::replace(&mut self.screen, screen) {
            self.before_print_view = Some(grid);
        }
        Task::batch([rerender, task.map(Message::PrintView)])
    }

    fn open_frame(&mut self, frame: usize) -> Task<Message> {
        let Some(Document::Roll(project)) = &self.document else {
            return Task::none();
        };
        let (mut screen, task) = frame_view::State::open(
            project.roll.clone(),
            frame,
            self.thumbnails.clone(),
            self.engine(),
            self.wgpu_renderer,
        );
        if let Screen::RollGrid(grid) = &self.screen {
            screen.set_selection(grid.selection().iter().copied().collect());
        }
        // A slider that the keyboard moved sends no release.
        self.history.end_drag();
        if let Screen::RollGrid(grid) =
            std::mem::replace(&mut self.screen, Screen::FrameView(Box::new(screen)))
        {
            self.before_frame_view = Some(grid);
        }
        task.map(Message::FrameView)
    }

    /// Keeps the window size in the settings for the next start.
    fn save_window_size(&mut self) {
        let window_size = Some(WindowSize {
            width: self.window_size.width.round() as u32,
            height: self.window_size.height.round() as u32,
        });
        self.save_settings(Settings {
            window_size,
            ..self.settings.clone()
        });
    }

    /// Gives the screens with file dialogs the default folder of the
    /// settings.
    fn apply_default_folder(&mut self) {
        let folder = &self.settings.default_folder;
        match &mut self.screen {
            Screen::Welcome(welcome) => welcome.set_default_folder(folder.clone()),
            Screen::RollSettings(form, welcome) => {
                form.set_default_folder(folder.clone());
                welcome.set_default_folder(folder.clone());
            }
            Screen::PrintImport(form, welcome) => {
                form.set_default_folder(folder.clone());
                welcome.set_default_folder(folder.clone());
            }
            Screen::Analysis(_)
            | Screen::RollGrid(_)
            | Screen::FrameView(_)
            | Screen::SessionGrid(_)
            | Screen::PrintView(_) => {}
        }
    }

    /// Gives the preset library to the screens with a metadata form.
    fn apply_presets(&mut self) {
        match &mut self.screen {
            Screen::RollSettings(form, _) => form.set_presets(&self.presets),
            Screen::RollGrid(grid) => grid.set_presets(&self.presets),
            Screen::Welcome(_)
            | Screen::PrintImport(..)
            | Screen::Analysis(_)
            | Screen::FrameView(_)
            | Screen::SessionGrid(_)
            | Screen::PrintView(_) => {}
        }
    }

    /// Opens the export dialog for the open document and the images selected
    /// in its grid.
    fn open_export(&mut self) {
        let Some(document) = &self.document else {
            tracing::warn!("the export opens only with an open document");
            return;
        };
        let source = match document {
            Document::Roll(project) => export::Source::roll(project, self.engine()),
            Document::Session(project) => {
                export::Source::session(project, self.session_engine.clone())
            }
        };
        let selection = match &self.screen {
            Screen::RollGrid(grid) => grid.selection().iter().copied().collect(),
            Screen::SessionGrid(grid) => grid.selection().iter().copied().collect(),
            _ => Vec::new(),
        };
        let presets = self.export_presets.clone();
        self.export = Some(export::State::new(
            source,
            document.file(),
            selection,
            presets,
        ));
    }

    /// Keeps `last` as the last export of the open document. It is not an undo
    /// step. Returns the auto-save task if it changed.
    fn remember_export(&mut self, last: toml::Table) -> Task<Message> {
        let known = match &mut self.document {
            Some(Document::Roll(project)) => &mut project.roll.last_export,
            Some(Document::Session(project)) => &mut project.session.last_export,
            None => return Task::none(),
        };
        if known.as_ref() == Some(&last) {
            return Task::none();
        }
        *known = Some(last);
        self.document_changed()
    }

    /// Keeps and saves the export presets. An error shows in the banner.
    fn save_export_presets(&mut self, presets: ExportPresets) {
        self.export_presets = presets;
        let Some(path) = &self.export_presets_path else {
            return;
        };
        if let Err(error) = self.export_presets.save(path) {
            let message = error_text(error);
            tracing::error!("{message}");
            self.error = Some(message);
        }
    }

    /// Adds the entries of `metadata` that are new to the preset library.
    fn remember_metadata(&mut self, metadata: &RollMetadata) {
        if self.presets.add_roll(metadata) {
            self.presets_changed();
        }
    }

    /// Goes back from the "Manage presets" dialog to the settings dialog
    /// and keeps the edits.
    fn close_presets(&mut self) {
        self.settings_page = SettingsPage::Settings;
        // An added entry that the user left empty is not kept.
        self.presets.drop_empty();
        self.presets_changed();
    }

    /// Saves the preset library and gives it to the screens.
    fn presets_changed(&mut self) {
        self.apply_presets();
        let Some(path) = &self.presets_path else {
            return;
        };
        if let Err(error) = self.presets.save(path) {
            let message = format!("{error:#}");
            tracing::error!("{message}");
            self.error = Some(message);
        }
    }

    /// Starts the backend selection for the GPU setting on its own thread,
    /// because opening a GPU can take about a second.
    fn select_gpu(&mut self) -> Task<Message> {
        self.gpu = None;
        let mode = self.settings.gpu;
        Task::perform(on_thread(move || Backend::select(mode)), move |selection| {
            let (backend, notice) = selection.unwrap_or_default();
            Message::GpuSelected(mode, backend, notice)
        })
    }

    /// Keeps the selected backend. A failed "On" also shows its error in
    /// the banner. A result for an older setting is dropped.
    fn gpu_selected(&mut self, mode: GpuMode, backend: Backend, notice: Option<GpuNotice>) {
        if mode != self.settings.gpu {
            return;
        }
        if let Some(GpuNotice::Error(text)) = &notice {
            self.error = Some(text.clone());
        }
        self.session_engine = self.session_engine.clone().with_backend(backend.clone());
        match &mut self.screen {
            Screen::FrameView(screen) => screen.set_backend(backend.clone()),
            Screen::PrintView(screen) => screen.set_backend(backend.clone()),
            _ => {}
        }
        self.gpu = Some((backend, notice));
    }

    /// A new engine with the shared thumbnail inputs, on the selected backend:
    /// the CPU until the selection ends. The screens keep their engine, so it
    /// stays the same while they run.
    fn engine(&self) -> Engine {
        let backend = self.gpu.as_ref().map(|(backend, _)| backend.clone());
        Engine::default()
            .with_backend(backend.unwrap_or_default())
            .with_thumbnail_cache(self.thumbnail_cache.clone())
    }

    /// The GPU line of the settings dialog.
    fn gpu_status(&self) -> String {
        match &self.gpu {
            None => "Looking for a GPU…".to_owned(),
            Some((Backend::Gpu(context), _)) => format!("Uses {}.", context.info()),
            Some((Backend::Cpu, Some(notice))) => notice.text().to_owned(),
            Some((Backend::Cpu, None)) => "The CPU processes the images.".to_owned(),
        }
    }

    fn save_settings(&mut self, settings: Settings) {
        if settings == self.settings {
            return;
        }
        self.settings = settings;
        self.apply_default_folder();
        let first = self.settings.frames_to_check_first;
        for grid in grids(&mut self.screen, &mut self.before_frame_view) {
            grid.set_check_first(first);
        }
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

/// The roll grid on `screen` and the one kept behind the frame view, so a
/// change of the roll reaches both. It takes the two fields, not the state,
/// so the caller can also borrow the open roll.
fn grids<'a>(
    screen: &'a mut Screen,
    before_frame_view: &'a mut Option<Box<roll_grid::State>>,
) -> impl Iterator<Item = &'a mut roll_grid::State> {
    let on_screen = match screen {
        Screen::RollGrid(grid) => Some(grid),
        _ => None,
    };
    on_screen
        .into_iter()
        .chain(before_frame_view)
        .map(Box::as_mut)
}

/// The session grid on `screen` and the one kept behind the print view, as
/// [`grids`] does for a roll.
fn session_grids<'a>(
    screen: &'a mut Screen,
    before_print_view: &'a mut Option<Box<session_grid::State>>,
) -> impl Iterator<Item = &'a mut session_grid::State> {
    let on_screen = match screen {
        Screen::SessionGrid(grid) => Some(grid),
        _ => None,
    };
    on_screen
        .into_iter()
        .chain(before_print_view)
        .map(Box::as_mut)
}

/// Window size of the first start, before the settings have one.
pub const DEFAULT_WINDOW_SIZE: Size = Size::new(1024.0, 768.0);

/// Time without edits before the stale thumbnails render again.
const RERENDER_DELAY: Duration = Duration::from_millis(300);

/// Time without changes before the auto-save writes the project file.
const AUTO_SAVE_DELAY: Duration = Duration::from_secs(1);

/// Waits for `duration` without blocking the executor of the window.
// shortcut: one sleeping thread for each change; use a timer of the runtime if changes come at a high rate.
async fn delay(duration: Duration) {
    _ = on_thread(move || thread::sleep(duration)).await;
}

/// Asks the user what to do with the unsaved changes of the open document;
/// `noun` is its word in the question.
async fn ask_save_changes(noun: &'static str) -> SaveChoice {
    let (save, discard, cancel) = ("Save", "Don't save", "Cancel");
    let answer = rfd::AsyncMessageDialog::new()
        .set_level(rfd::MessageLevel::Warning)
        .set_title("Changes not saved")
        .set_description(format!(
            "The {noun} has changes that are not saved. Save them before you continue?"
        ))
        .set_buttons(rfd::MessageButtons::YesNoCancelCustom(
            save.to_owned(),
            discard.to_owned(),
            cancel.to_owned(),
        ))
        .show()
        .await;
    // Some platforms give the button label, others the standard result.
    match answer {
        rfd::MessageDialogResult::Yes => SaveChoice::Save,
        rfd::MessageDialogResult::No => SaveChoice::Discard,
        rfd::MessageDialogResult::Custom(label) if label == save => SaveChoice::Save,
        rfd::MessageDialogResult::Custom(label) if label == discard => SaveChoice::Discard,
        _ => SaveChoice::Cancel,
    }
}

/// Asks the user to confirm "Apply to roll", because it changes all frames.
async fn ask_apply_to_roll(question: &'static str) -> bool {
    let answer = rfd::AsyncMessageDialog::new()
        .set_level(rfd::MessageLevel::Info)
        .set_title("Apply to roll")
        .set_description(question)
        .set_buttons(rfd::MessageButtons::OkCancel)
        .show()
        .await;
    matches!(
        answer,
        rfd::MessageDialogResult::Ok | rfd::MessageDialogResult::Yes
    )
}

/// The edit shortcuts: Ctrl/Cmd+C and Ctrl/Cmd+V copy and paste the
/// settings; Ctrl/Cmd+L and Ctrl/Cmd+R turn left and right; Ctrl/Cmd+Z
/// undoes; Ctrl/Cmd+Shift+Z and Ctrl/Cmd+Y redo.
/// A key that a text field took is not a shortcut.
fn edit_key(event: Event, status: event::Status, _window: window::Id) -> Option<Message> {
    if status == event::Status::Captured {
        return None;
    }
    let Event::Keyboard(keyboard::Event::KeyPressed {
        key: Key::Character(key),
        modifiers,
        ..
    }) = event
    else {
        return None;
    };
    if !modifiers.command() {
        return None;
    }
    match key.to_lowercase().as_str() {
        "z" if modifiers.shift() => Some(Message::Redo),
        "z" => Some(Message::Undo),
        "y" => Some(Message::Redo),
        "c" => Some(Message::Copy),
        "v" => Some(Message::Paste),
        "l" => Some(Message::Orient(Turn::Left)),
        "r" => Some(Message::Orient(Turn::Right)),
        _ => None,
    }
}

/// Escape closes the settings dialog.
fn dialog_key(event: Event, _status: event::Status, _window: window::Id) -> Option<Message> {
    is_escape(&event).then_some(Message::Settings(settings::Message::Close))
}

/// Esc closes the export dialog; the dialog ignores it while the export runs.
fn export_key(event: Event, _status: event::Status, _window: window::Id) -> Option<Message> {
    is_escape(&event).then_some(Message::Export(export::Message::Close))
}

/// Esc in the "Manage presets" dialog goes back to the settings dialog.
fn presets_key(event: Event, _status: event::Status, _window: window::Id) -> Option<Message> {
    is_escape(&event).then_some(Message::Presets(presets::Message::Close))
}

/// Esc in the "About Inverso" dialog goes back to the settings dialog.
fn about_key(event: Event, _status: event::Status, _window: window::Id) -> Option<Message> {
    is_escape(&event).then_some(Message::About(about::Message::Close))
}

fn is_escape(event: &Event) -> bool {
    matches!(
        event,
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: Key::Named(keyboard::key::Named::Escape),
            ..
        })
    )
}

/// A project file has a name that ends with `.inverso.toml`, for example
/// `roll.inverso.toml`. After a rename to another `.toml` name, the content
/// tells it.
fn is_project_file(path: &Path) -> bool {
    let name = path.file_name().and_then(|name| name.to_str());
    name.is_some_and(|name| {
        name.ends_with(".inverso.toml") || (name.ends_with(".toml") && file_kind(path).is_ok())
    })
}

/// A message over the screen, with a button that sends `dismiss`.
fn banner(
    message: &str,
    style: fn(&Theme) -> container::Style,
    dismiss: Message,
) -> Element<'_, Message> {
    container(
        row![
            text(message).width(Length::Fill),
            button("Dismiss").on_press(dismiss),
        ]
        .spacing(12),
    )
    .padding(8)
    .width(Length::Fill)
    .style(style)
    .into()
}

#[cfg(test)]
mod tests;
