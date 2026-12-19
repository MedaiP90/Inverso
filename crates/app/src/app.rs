//! Top level of the app: the current screen, navigation, the error banner,
//! the app settings, and the save and open of the project file.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use iced::futures::channel::oneshot;
use iced::keyboard::Key;
use iced::widget::{button, column, container, image, row, stack, text};
use iced::{Element, Event, Length, Size, Subscription, Task, Theme, event, keyboard, window};
use inverso_engine::{Backend, Engine, ExportPresets, GpuMode, GpuNotice};
use inverso_project::{FrameOverrides, Roll, RollMetadata};

use crate::edit::{Command, History, Turn};
use crate::presets::Presets;
use crate::preview::orient_handle;
use crate::screens::{
    Action, BuildCommand, Destination, Project, analysis, error_text, export, frame_view, presets,
    roll_grid, roll_settings, settings, welcome,
};
use crate::settings::{Settings, WindowSize};
use crate::theme::{self, amber};
use crate::widgets::renderer_probe;

/// The screen that the window shows, with its state.
#[derive(Debug)]
enum Screen {
    Welcome(welcome::State),
    /// The new roll dialog over the welcome screen.
    RollSettings(roll_settings::State, welcome::State),
    Analysis(analysis::State),
    RollGrid(roll_grid::State),
    FrameView(Box<frame_view::State>),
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
    /// The "Manage presets" dialog shows in place of the settings dialog.
    presets_open: bool,
    /// The export dialog over the roll grid; `None` while it is closed.
    export: Option<export::State>,
    /// The export presets of the user.
    export_presets: ExportPresets,
    /// `None` if the system has no config folder: then the presets are not saved.
    export_presets_path: Option<PathBuf>,
    /// Last non-fatal error, shown in a banner until the user dismisses it.
    error: Option<String>,
    /// The open roll; `None` until the user makes or opens one.
    project: Option<Project>,
    /// The roll settings form of the running analysis, shown again on cancel.
    before_analysis: Option<roll_settings::State>,
    /// The roll grid while the frame view shows, so the selection stays.
    before_frame_view: Option<roll_grid::State>,
    /// Thumbnails of the open roll, by frame index. A stale thumbnail stays
    /// until its new render is ready.
    thumbnails: HashMap<usize, image::Handle>,
    /// Frames whose thumbnail is older than the roll: the edit generation
    /// of the last change of each.
    stale: HashMap<usize, u64>,
    /// Increases with each edit. Only the last edit of a quick series
    /// starts the thumbnail render.
    edit_generation: u64,
    /// Stops the running thumbnail render when a newer one starts.
    rerender_cancel: Arc<AtomicBool>,
    /// Undo and redo of the edits of the open roll.
    history: History,
    /// Overrides that "Copy settings" copied.
    clipboard: Option<FrameOverrides>,
    /// Frames that failed in the last analysis: index and error text.
    frame_errors: Vec<(usize, String)>,
    /// Size of the window in logical pixels. The roll grid fits its columns
    /// to the width, and the settings keep the size for the next start.
    window_size: Size,
    /// The open roll has changes that are not in its project file.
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
    Analysis(analysis::Message),
    RollGrid(roll_grid::Message),
    FrameView(frame_view::Message),
    Settings(settings::Message),
    Presets(presets::Message),
    Export(export::Message),
    FileDropped(PathBuf),
    WindowResized(Size),
    ErrorDismissed,
    /// Save the open project now (Ctrl/Cmd+S).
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
    /// The backend selection for this GPU mode ended.
    GpuSelected(GpuMode, Backend, Option<GpuNotice>),
    /// The window renderer is known: `true` for `wgpu`, `false` for the
    /// software renderer.
    RendererDetected(bool),
}

/// A step that closes the open roll: its unsaved changes are lost after it.
#[derive(Debug, Clone)]
pub enum Leave {
    CloseRoll,
    OpenProject(PathBuf),
    Analyze(Box<Project>),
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
        let task = file.map_or_else(Task::none, |file| state.import_dropped(file));
        let gpu = state.select_gpu();
        (state, Task::batch([task, gpu]))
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
            presets_open: false,
            export: None,
            export_presets: ExportPresets::default(),
            export_presets_path: None,
            error: None,
            project: None,
            before_analysis: None,
            before_frame_view: None,
            thumbnails: HashMap::new(),
            stale: HashMap::new(),
            edit_generation: 0,
            rerender_cancel: Arc::default(),
            history: History::default(),
            clipboard: None,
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
            Screen::Analysis(_) => Destination::Analysis,
            Screen::RollGrid(_) => Destination::RollGrid,
            Screen::FrameView(_) => Destination::FrameView,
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

    pub fn project(&self) -> Option<&Project> {
        self.project.as_ref()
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
            (Screen::RollSettings(screen, _), Message::RollSettings(message)) => {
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
            (_, Message::Export(message)) => match &mut self.export {
                Some(dialog) => dialog.update(message).map(Message::Export),
                None => Action::None,
            },
            (_, Message::FileDropped(path)) => return self.import_dropped(path),
            (screen, Message::WindowResized(size)) => {
                self.window_size = size;
                if let Screen::RollGrid(grid) = screen {
                    let _ = grid.update(roll_grid::Message::Resized(size.width));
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
                if let Screen::FrameView(view) = screen {
                    view.set_wgpu_renderer(wgpu);
                }
                Action::None
            }
            (_, Message::ErrorDismissed) => {
                self.error = None;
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
            (Screen::FrameView(_), Message::Copy) => {
                return self.update(Message::FrameView(frame_view::Message::CopySettings));
            }
            (Screen::FrameView(_), Message::Paste) => {
                return self.update(Message::FrameView(frame_view::Message::PasteSettings));
            }
            (Screen::RollGrid(_), Message::Orient(turn)) => {
                return self.update(Message::RollGrid(roll_grid::Message::Orient(turn)));
            }
            (Screen::FrameView(_), Message::Orient(turn)) => {
                return self.update(Message::FrameView(frame_view::Message::Orient(turn)));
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
                if generation != self.edit_generation {
                    return Task::none();
                }
                return self.rerender_stale();
            }
            (_, Message::ThumbnailRendered(rendered)) => {
                self.thumbnail_rendered(rendered);
                Action::None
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
            Screen::Analysis(screen) => screen.view().map(Message::Analysis),
            Screen::RollGrid(screen) => screen.view().map(Message::RollGrid),
            Screen::FrameView(screen) => screen.view().map(Message::FrameView),
        };
        let screen = match &self.error {
            None => screen,
            Some(error) => column![error_banner(error), screen].into(),
        };
        // A click outside does not close the export dialog, so its typed values stay.
        if let Some(dialog) = &self.export {
            return theme::modal(screen, dialog.view().map(Message::Export), None);
        }
        if !self.settings_open {
            return screen;
        }
        if self.presets_open {
            return theme::modal(
                screen,
                presets::view(&self.presets).map(Message::Presets),
                Some(Message::Presets(presets::Message::Close)),
            );
        }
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

    pub fn subscription(&self) -> Subscription<Message> {
        // The dialog takes the keys: the screen behind it gets none.
        let (screen_keys, edit_keys) = if self.export.is_some() {
            (event::listen_with(export_key), Subscription::none())
        } else if self.presets_open {
            (event::listen_with(presets_key), Subscription::none())
        } else if self.settings_open {
            (event::listen_with(dialog_key), Subscription::none())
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

    /// The keys of the roll grid and of the frame view.
    fn screen_keys(&self) -> Subscription<Message> {
        match self.screen {
            Screen::RollGrid(_) => keyboard::listen()
                .map(|event| Message::RollGrid(roll_grid::Message::Keyboard(event))),
            Screen::FrameView(_) => keyboard::listen()
                .map(|event| Message::FrameView(frame_view::Message::Keyboard(event))),
            Screen::RollSettings(..) => event::listen_with(|event, _status, _window| {
                is_escape(&event).then_some(Message::RollSettings(roll_settings::Message::Back))
            }),
            _ => Subscription::none(),
        }
    }

    /// The edit shortcuts, on the screens that edit the roll.
    fn edit_keys(&self) -> Subscription<Message> {
        match self.screen {
            // The metadata dialog of the grid takes the keys for its text fields.
            Screen::RollGrid(ref grid) if grid.is_editing_metadata() => Subscription::none(),
            Screen::RollGrid(_) | Screen::FrameView(_) => event::listen_with(edit_key),
            _ => Subscription::none(),
        }
    }

    fn perform(&mut self, action: Action<Message>) -> Task<Message> {
        match action {
            Action::None => {}
            Action::Navigate(destination) => self.navigate(destination),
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
            Action::CloseRoll => return self.leave(Leave::CloseRoll),
            Action::Analyzed(analyzed) => {
                let save = self.finish_analysis(*analyzed);
                self.navigate(Destination::RollGrid);
                return save;
            }
            Action::OpenFrame(frame) => return self.open_frame(frame),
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
            Action::DragEnd => self.history.end_drag(),
            Action::CopySettings(frame) => {
                self.clipboard = self
                    .project
                    .as_ref()
                    .and_then(|project| project.roll.frames.get(frame))
                    .map(|frame| frame.overrides.clone());
            }
            Action::PasteSettings(frames) => {
                let Some(copied) = self.clipboard.clone() else {
                    return Task::none();
                };
                return self.edit(|history, roll| {
                    let command = Command::paste(roll, frames, &copied);
                    history.apply(roll, command)
                });
            }
            Action::ResetFrames(frames) => {
                return self.edit(|history, roll| {
                    let command = Command::reset(roll, frames);
                    history.apply(roll, command)
                });
            }
            Action::Orient(frames, turn) => {
                let edit = self.edit(|history, roll| {
                    let command = Command::orient(roll, frames.iter().copied(), turn);
                    history.apply(roll, command)
                });
                self.turn_previews(&frames, turn);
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

    /// Keeps `project` and runs its analysis. The roll settings form is kept
    /// for a cancel.
    fn start_analysis(&mut self, project: Project) -> Task<Message> {
        let (screen, task) = analysis::State::start(project.roll.clone(), self.engine());
        self.project = Some(project);
        self.history.clear();
        self.unsaved = false;
        let previous = std::mem::replace(&mut self.screen, Screen::Analysis(screen));
        self.before_analysis = match previous {
            Screen::RollSettings(form, _) => Some(form),
            _ => None,
        };
        task.map(Message::Analysis)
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
        let Some(project) = &mut self.project else {
            return Task::none();
        };
        // An opened project gives back the same roll: nothing to save.
        if project.roll == analyzed.roll {
            return Task::none();
        }
        project.roll = analyzed.roll;
        self.roll_changed()
    }

    /// Opens the project file `file`. An analyzed roll only gets its
    /// thumbnails; a roll without analysis is analyzed.
    fn open_project(&mut self, file: PathBuf) -> Task<Message> {
        let roll = match inverso_project::load(&file) {
            Ok(roll) => roll,
            Err(error) => {
                let message = error_text(error);
                tracing::error!("{message}");
                self.error = Some(message);
                return Task::none();
            }
        };
        self.add_recent_project(&file);
        let project = Project { roll, file };
        if project.roll.negative.is_none() {
            return self.start_analysis(project);
        }
        let (screen, task) = analysis::State::open(project.roll.clone(), self.engine());
        self.project = Some(project);
        self.history.clear();
        self.unsaved = false;
        self.screen = Screen::Analysis(screen);
        self.before_analysis = None;
        task.map(Message::Analysis)
    }

    /// Runs `change` on the history and the open roll. `change` gives the
    /// frames that it changed, or `None` if nothing changed. The frame view
    /// renders again at once; the thumbnails render after
    /// [`RERENDER_DELAY`] without edits.
    fn edit(
        &mut self,
        change: impl FnOnce(&mut History, &mut Roll) -> Option<Vec<usize>>,
    ) -> Task<Message> {
        let Some(project) = &mut self.project else {
            return Task::none();
        };
        let Some(affected) = change(&mut self.history, &mut project.roll) else {
            return Task::none();
        };
        if let Screen::RollGrid(grid) = &mut self.screen {
            grid.set_metadata(&project.roll.metadata);
        }
        if let Some(grid) = &mut self.before_frame_view {
            grid.set_metadata(&project.roll.metadata);
        }
        // A metadata change has no affected frames: save it, render nothing.
        if affected.is_empty() {
            let metadata = project.roll.metadata.clone();
            self.remember_metadata(&metadata);
            return self.roll_changed();
        }
        for &index in &affected {
            let Some(frame) = project.roll.frames.get(index) else {
                continue;
            };
            if let Screen::RollGrid(grid) = &mut self.screen {
                grid.update_check(index, frame);
            }
            if let Some(grid) = &mut self.before_frame_view {
                grid.update_check(index, frame);
            }
        }
        self.edit_generation += 1;
        let generation = self.edit_generation;
        self.stale
            .extend(affected.iter().map(|&frame| (frame, generation)));
        let preview = match &mut self.screen {
            Screen::FrameView(view) => view
                .set_roll(project.roll.clone(), &affected)
                .map(Message::FrameView),
            _ => Task::none(),
        };
        let rerender =
            Task::future(delay(RERENDER_DELAY)).map(move |()| Message::RenderStale(generation));
        Task::batch([preview, rerender, self.roll_changed()])
    }

    /// Turns the paste buttons of the screens on when settings were copied.
    fn sync_can_paste(&mut self) {
        let can_paste = self.clipboard.is_some();
        match &mut self.screen {
            Screen::RollGrid(grid) => grid.set_can_paste(can_paste),
            Screen::FrameView(view) => view.set_can_paste(can_paste),
            _ => {}
        }
        if let Some(grid) = &mut self.before_frame_view {
            grid.set_can_paste(can_paste);
        }
    }

    /// Renders the stale thumbnails again. A render that still runs stops.
    fn rerender_stale(&mut self) -> Task<Message> {
        let Some(project) = &self.project else {
            return Task::none();
        };
        self.rerender_cancel.store(true, Ordering::Relaxed);
        self.rerender_cancel = Arc::default();
        let mut frames: Vec<(usize, u64)> = self.stale.iter().map(|(&f, &g)| (f, g)).collect();
        frames.sort_unstable();
        let stream = analysis::rerender_thumbnails(
            project.roll.clone(),
            frames,
            self.engine(),
            Arc::clone(&self.rerender_cancel),
        );
        Task::run(stream, Message::ThumbnailRendered)
    }

    /// Shows a new thumbnail. The frame stays stale if it changed again
    /// after the render started.
    fn thumbnail_rendered(&mut self, (frame, generation, result): analysis::Rerendered) {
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
    }

    /// Shows `thumbnail` for the frame at `frame` on all screens.
    fn show_thumbnail(&mut self, frame: usize, thumbnail: image::Handle) {
        if let Screen::RollGrid(grid) = &mut self.screen {
            grid.set_thumbnail(frame, thumbnail.clone());
        }
        if let Some(grid) = &mut self.before_frame_view {
            grid.set_thumbnail(frame, thumbnail.clone());
        }
        if let Screen::FrameView(view) = &mut self.screen {
            view.set_thumbnail(frame, thumbnail.clone());
        }
        self.thumbnails.insert(frame, thumbnail);
    }

    /// Marks the open roll as changed. With auto-save on, it returns a task
    /// that saves the roll [`AUTO_SAVE_DELAY`] after the last change.
    fn roll_changed(&mut self) -> Task<Message> {
        self.unsaved = true;
        if !self.settings.auto_save {
            return Task::none();
        }
        self.save_generation += 1;
        let generation = self.save_generation;
        Task::future(delay(AUTO_SAVE_DELAY)).map(move |()| Message::AutoSave(generation))
    }

    /// Does `leave` when the open roll has no unsaved changes. With auto-save
    /// on, it saves them first. If changes stay unsaved (auto-save off or a
    /// failed save), it asks the user before `leave`.
    fn leave(&mut self, leave: Leave) -> Task<Message> {
        self.auto_save();
        if !self.unsaved {
            return self.do_leave(leave);
        }
        Task::perform(ask_save_changes(), move |choice| {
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
            Leave::CloseRoll => {
                self.navigate(Destination::Welcome);
                Task::none()
            }
            Leave::OpenProject(file) => self.open_project(file),
            Leave::Analyze(project) => self.start_analysis(*project),
            Leave::Exit => {
                self.save_window_size();
                iced::exit()
            }
        }
    }

    /// Saves the changes of the open roll now, if auto-save is on.
    fn auto_save(&mut self) {
        if self.unsaved && self.settings.auto_save {
            self.save_project();
        }
    }

    /// Writes the open roll to its project file. An error shows in the banner
    /// and the roll stays unsaved.
    fn save_project(&mut self) {
        let Some(project) = &self.project else {
            return;
        };
        if let Err(error) = inverso_project::save(&project.roll, &project.file) {
            let message = error_text(error);
            tracing::error!("{message}");
            self.error = Some(message);
            return;
        }
        tracing::info!(file = %project.file.display(), "project saved");
        self.unsaved = false;
        let file = project.file.clone();
        self.add_recent_project(&file);
    }

    fn add_recent_project(&mut self, file: &Path) {
        let mut settings = self.settings.clone();
        settings.add_recent_project(file);
        self.save_settings(settings);
    }

    fn navigate(&mut self, destination: Destination) {
        let next = match destination {
            Destination::Welcome => {
                Screen::Welcome(welcome::State::new(self.settings.recent_projects.clone()))
            }
            Destination::RollSettings => Screen::RollSettings(
                self.before_analysis.take().unwrap_or_default(),
                welcome::State::new(self.settings.recent_projects.clone()),
            ),
            Destination::Analysis => Screen::Analysis(analysis::State::default()),
            Destination::RollGrid => match self.before_frame_view.take() {
                Some(mut grid) => {
                    let _ = grid.update(roll_grid::Message::Resized(self.window_size.width));
                    Screen::RollGrid(grid)
                }
                None => {
                    let Some(grid) = self.roll_grid() else {
                        tracing::warn!("the roll grid opens only with an open roll");
                        return;
                    };
                    Screen::RollGrid(grid)
                }
            },
            Destination::FrameView => {
                tracing::warn!("the frame view opens only with a frame of the open roll");
                return;
            }
            Destination::Settings => {
                self.settings_open = true;
                return;
            }
            Destination::Presets => {
                self.presets_open = true;
                return;
            }
            Destination::Export => {
                self.open_export();
                return;
            }
        };
        self.screen = next;
        self.apply_default_folder();
        self.apply_presets();
        if destination == Destination::Welcome {
            self.before_frame_view = None;
        }
    }

    /// Makes the roll grid of the open roll. The tiles share the cached
    /// thumbnail handles, so the images are not uploaded again.
    /// `None` without an open roll.
    fn roll_grid(&self) -> Option<roll_grid::State> {
        let project = self.project.as_ref()?;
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
    /// import of a new roll. The window sends one event for each dropped path.
    fn import_dropped(&mut self, path: PathBuf) -> Task<Message> {
        if is_project_file(&path) {
            return self.leave(Leave::OpenProject(path));
        }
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
            Screen::Analysis(_) | Screen::RollGrid(_) | Screen::FrameView(_) => {}
        }
    }

    /// Gives the preset library to the screens with a metadata form.
    fn apply_presets(&mut self) {
        match &mut self.screen {
            Screen::RollSettings(form, _) => form.set_presets(&self.presets),
            Screen::RollGrid(grid) => grid.set_presets(&self.presets),
            Screen::Welcome(_) | Screen::Analysis(_) | Screen::FrameView(_) => {}
        }
    }

    /// Opens the export dialog for the open roll and the frames selected in
    /// the roll grid.
    fn open_export(&mut self) {
        let Some(project) = &self.project else {
            tracing::warn!("the export opens only with an open roll");
            return;
        };
        let selection = match &self.screen {
            Screen::RollGrid(grid) => grid.selection().iter().copied().collect(),
            _ => Vec::new(),
        };
        self.export = Some(export::State::new(
            project,
            selection,
            self.export_presets.clone(),
            self.engine(),
        ));
    }

    /// Keeps `last` as the last export of the open roll. It is not an undo
    /// step. Returns the auto-save task if it changed.
    fn remember_export(&mut self, last: toml::Table) -> Task<Message> {
        let Some(project) = &mut self.project else {
            return Task::none();
        };
        if project.roll.last_export.as_ref() == Some(&last) {
            return Task::none();
        }
        project.roll.last_export = Some(last);
        self.roll_changed()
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
        self.presets_open = false;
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
        let (sender, receiver) = oneshot::channel();
        thread::spawn(move || {
            _ = sender.send(Backend::select(mode));
        });
        Task::perform(receiver, move |selection| {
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
        if let Screen::FrameView(screen) = &mut self.screen {
            screen.set_backend(backend.clone());
        }
        self.gpu = Some((backend, notice));
    }

    /// A new engine on the selected backend: the CPU until the selection
    /// ends. The screens keep their engine, so it stays the same while
    /// they run.
    fn engine(&self) -> Engine {
        let backend = self.gpu.as_ref().map(|(backend, _)| backend.clone());
        Engine::default().with_backend(backend.unwrap_or_default())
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
        if let Screen::RollGrid(grid) = &mut self.screen {
            grid.set_check_first(first);
        }
        if let Some(grid) = &mut self.before_frame_view {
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

/// Window size of the first start, before the settings have one.
pub const DEFAULT_WINDOW_SIZE: Size = Size::new(1024.0, 768.0);

/// Time without edits before the stale thumbnails render again.
const RERENDER_DELAY: Duration = Duration::from_millis(300);

/// Time without changes before the auto-save writes the project file.
const AUTO_SAVE_DELAY: Duration = Duration::from_secs(1);

/// Waits for `duration` without blocking the executor of the window.
// shortcut: one sleeping thread for each change; use a timer of the runtime if changes come at a high rate.
async fn delay(duration: Duration) {
    let (sender, receiver) = oneshot::channel();
    thread::spawn(move || {
        thread::sleep(duration);
        _ = sender.send(());
    });
    _ = receiver.await;
}

/// Asks the user what to do with the unsaved changes of the open roll.
async fn ask_save_changes() -> SaveChoice {
    let (save, discard, cancel) = ("Save", "Don't save", "Cancel");
    let answer = rfd::AsyncMessageDialog::new()
        .set_level(rfd::MessageLevel::Warning)
        .set_title("Changes not saved")
        .set_description("The roll has changes that are not saved. Save them before you continue?")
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
/// `roll.inverso.toml`.
fn is_project_file(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.ends_with(".inverso.toml"))
}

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
    use inverso_core::{DensityRange, EndPoints, FilmBase, NegativeParams};
    use inverso_engine::SourceKind;
    use inverso_project::{FilmFormat, FilmType, Frame, Orientation, Roll};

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
            // The project folder does not exist, so the save fails and the
            // app asks before it closes the roll.
            (
                Message::RollGrid(roll_grid::Message::CloseRoll),
                Destination::RollGrid,
            ),
            (
                Message::UnsavedAnswered(Leave::CloseRoll, SaveChoice::Discard),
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

    fn grid(state: &State) -> &roll_grid::State {
        match &state.screen {
            Screen::RollGrid(grid) => grid,
            _ => panic!("expected the roll grid"),
        }
    }

    fn frame_overrides(state: &State) -> Vec<FrameOverrides> {
        let roll = &state.project.as_ref().unwrap().roll;
        roll.frames
            .iter()
            .map(|frame| frame.overrides.clone())
            .collect()
    }

    #[test]
    fn paste_to_the_grid_selection_is_one_undo_step() {
        let mut state = state_with_roll(4);
        state.project.as_mut().unwrap().roll.frames[0]
            .overrides
            .tint = Some(0.2);
        let _ = state.update(Message::RollGrid(roll_grid::Message::Clicked(0)));
        assert!(!grid(&state).can_paste());
        let _ = state.update(Message::Copy);
        assert!(grid(&state).can_paste());
        // Ctrl+click adds frames 1 to 3 and removes frame 0.
        let ctrl = keyboard::Event::ModifiersChanged(keyboard::Modifiers::COMMAND);
        let _ = state.update(Message::RollGrid(roll_grid::Message::Keyboard(ctrl)));
        for frame in 1..=3 {
            let _ = state.update(Message::RollGrid(roll_grid::Message::Clicked(frame)));
        }
        let _ = state.update(Message::RollGrid(roll_grid::Message::Clicked(0)));
        let _ = state.update(Message::RollGrid(roll_grid::Message::PasteSettings));

        assert!(frame_overrides(&state).iter().all(|o| o.tint == Some(0.2)));
        assert!(state.unsaved);
        assert_eq!(state.stale.len(), 3);
        let _ = state.update(Message::Undo);
        let after_undo = frame_overrides(&state);
        assert_eq!(after_undo[0].tint, Some(0.2));
        assert!(after_undo[1..].iter().all(FrameOverrides::is_empty));
        let _ = state.update(Message::Redo);
        assert!(frame_overrides(&state).iter().all(|o| o.tint == Some(0.2)));
    }

    /// The orientation and the mirror of the frame at `index`.
    fn orientation(state: &State, index: usize) -> (Orientation, bool) {
        let overrides = &frame_overrides(state)[index];
        (overrides.orientation.unwrap_or_default(), overrides.mirror)
    }

    /// The frame view of frame 1 after `turns`.
    fn turned_frame(turns: &[Turn]) -> State {
        let mut state = state_with_roll(3);
        let _ = state.update(Message::RollGrid(roll_grid::Message::Opened(1)));
        for &turn in turns {
            let _ = state.update(Message::FrameView(frame_view::Message::Orient(turn)));
        }
        state
    }

    #[test]
    fn four_rotations_in_each_direction_return_to_the_start() {
        for turn in [Turn::Left, Turn::Right] {
            let state = turned_frame(&[turn; 3]);
            assert_ne!(orientation(&state, 1), (Orientation::Upright, false));

            let state = turned_frame(&[turn; 4]);
            assert_eq!(orientation(&state, 1), (Orientation::Upright, false));
            assert!(frame_overrides(&state)[1].is_empty());
        }
        let state = turned_frame(&[Turn::Left]);
        assert_eq!(orientation(&state, 1), (Orientation::Cw270, false));
    }

    #[test]
    fn two_flips_on_the_same_axis_return_to_the_start() {
        let start = [Turn::Right];
        for flip in [Turn::FlipHorizontally, Turn::FlipVertically] {
            let once = turned_frame(&[Turn::Right, flip]);
            assert!(orientation(&once, 1).1);

            let twice = turned_frame(&[Turn::Right, flip, flip]);
            assert_eq!(
                orientation(&twice, 1),
                orientation(&turned_frame(&start), 1)
            );
        }
    }

    #[test]
    fn a_horizontal_and_a_vertical_flip_make_a_half_turn() {
        let flips = [Turn::Right, Turn::FlipHorizontally, Turn::FlipVertically];
        let half_turn = [Turn::Right, Turn::Right, Turn::Right];

        assert_eq!(
            orientation(&turned_frame(&flips), 1),
            orientation(&turned_frame(&half_turn), 1)
        );
        assert_eq!(
            orientation(&turned_frame(&flips), 1),
            (Orientation::Cw270, false)
        );
    }

    #[test]
    fn one_click_is_one_undo_step() {
        let mut state = turned_frame(&[Turn::Right, Turn::FlipHorizontally]);

        let _ = state.update(Message::Undo);
        assert_eq!(orientation(&state, 1), (Orientation::Cw90, false));
        let _ = state.update(Message::Undo);
        assert_eq!(orientation(&state, 1), (Orientation::Upright, false));
    }

    #[test]
    fn grid_rotation_of_three_frames_is_one_undo_step() {
        let mut state = state_with_roll(4);
        let _ = state.update(Message::RollGrid(roll_grid::Message::Clicked(0)));
        let shift = keyboard::Event::ModifiersChanged(keyboard::Modifiers::SHIFT);
        let _ = state.update(Message::RollGrid(roll_grid::Message::Keyboard(shift)));
        let _ = state.update(Message::RollGrid(roll_grid::Message::Clicked(2)));

        let _ = state.update(Message::Orient(Turn::Right));

        for frame in 0..3 {
            assert_eq!(orientation(&state, frame), (Orientation::Cw90, false));
        }
        assert_eq!(orientation(&state, 3), (Orientation::Upright, false));
        let _ = state.update(Message::Undo);
        assert!(frame_overrides(&state).iter().all(FrameOverrides::is_empty));
    }

    #[test]
    fn a_rendered_thumbnail_clears_only_its_own_stale_generation() {
        let mut state = state_with_roll(2);
        state.stale.insert(0, 2);
        let thumbnail = image::Handle::from_rgba(1, 1, vec![0; 4]);

        state.thumbnail_rendered((0, 1, Ok(thumbnail.clone())));
        assert_eq!(state.stale.get(&0), Some(&2));
        state.thumbnail_rendered((0, 2, Ok(thumbnail)));
        assert!(state.stale.is_empty() && state.thumbnail(0).is_some());
    }

    #[test]
    fn undo_and_redo_keys_need_the_command_key() {
        let key = |text: &str, modifiers| {
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: Key::Character(text.into()),
                modified_key: Key::Character(text.into()),
                physical_key: keyboard::key::Physical::Unidentified(
                    keyboard::key::NativeCode::Unidentified,
                ),
                location: keyboard::Location::Standard,
                modifiers,
                text: None,
                repeat: false,
            })
        };
        let command = keyboard::Modifiers::COMMAND;
        let shift = command | keyboard::Modifiers::SHIFT;
        let message = |event| edit_key(event, event::Status::Ignored, window::Id::unique());

        assert!(matches!(message(key("z", command)), Some(Message::Undo)));
        assert!(matches!(message(key("Z", shift)), Some(Message::Redo)));
        assert!(matches!(message(key("y", command)), Some(Message::Redo)));
        assert!(matches!(message(key("c", command)), Some(Message::Copy)));
        assert!(matches!(message(key("v", command)), Some(Message::Paste)));
        assert!(matches!(
            message(key("l", command)),
            Some(Message::Orient(Turn::Left))
        ));
        assert!(matches!(
            message(key("r", command)),
            Some(Message::Orient(Turn::Right))
        ));
        assert!(message(key("z", keyboard::Modifiers::empty())).is_none());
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
        let Screen::RollSettings(form, _) = &state.screen else {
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
    fn settings_dialog_opens_over_the_screen_and_closes() {
        let mut state = state();
        let _ = state.update(Message::Welcome(welcome::Message::OpenSettings));
        assert!(state.settings_open);
        assert_eq!(state.destination(), Destination::Welcome);
        let _ = state.update(Message::Settings(settings::Message::Close));
        assert!(!state.settings_open);
    }

    #[test]
    fn gpu_selection_shows_its_message_and_drops_an_old_result() {
        let mut state = state();
        assert_eq!(state.gpu_status(), "Looking for a GPU…");

        let failed = GpuNotice::Error("GPU failed".to_owned());
        let _ = state.update(Message::GpuSelected(
            GpuMode::On,
            Backend::Cpu,
            Some(failed),
        ));
        assert!(
            state.gpu.is_none(),
            "a result for an old mode must be dropped"
        );

        state.settings.gpu = GpuMode::On;
        let failed = GpuNotice::Error("GPU failed".to_owned());
        let _ = state.update(Message::GpuSelected(
            GpuMode::On,
            Backend::Cpu,
            Some(failed),
        ));
        assert_eq!(state.gpu_status(), "GPU failed");
        assert_eq!(state.error(), Some("GPU failed"));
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
        let changed = Settings {
            version: 2,
            ..Settings::default()
        };
        let _ = state.perform(Action::SaveSettings(changed.clone()));
        assert_eq!(state.settings(), &changed);
        assert_eq!(Settings::load(&path), changed);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn exit_saves_the_window_size() {
        let dir = std::env::temp_dir().join(format!("inverso-app-window-{}", std::process::id()));
        let path = dir.join("settings.toml");
        let mut state = State::new(Settings::default(), Some(path.clone()));
        let _ = state.update(Message::WindowResized(Size::new(1600.4, 900.0)));
        let _ = state.update(Message::CloseRequested);
        let expected = Some(WindowSize {
            width: 1600,
            height: 900,
        });
        assert_eq!(Settings::load(&path).window_size, expected);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A temporary folder with the project file path of an analyzed roll.
    fn analyzed_project(name: &str) -> Project {
        let dir = std::env::temp_dir().join(format!("inverso-app-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let frames = (1..=2)
            .map(|number| Frame::new(number, dir.join(format!("{number:02}.tif"))))
            .collect();
        let mut roll = Roll::new(FilmType::C41, FilmFormat::Mm35, frames);
        roll.negative = Some(NegativeParams {
            film_base: FilmBase::try_new([0.8, 0.5, 0.3]).unwrap(),
            end_points: EndPoints::Rgb([
                DensityRange::new(0.1, 1.9),
                DensityRange::new(0.15, 2.1),
                DensityRange::new(0.2, 2.5),
            ]),
            reference_exposure: None,
        });
        Project {
            roll,
            file: dir.join(inverso_project::PROJECT_FILE_NAME),
        }
    }

    #[test]
    fn saved_project_opens_with_the_same_roll() {
        let project = analyzed_project("round-trip");
        let mut saved = state();
        saved.project = Some(project.clone());

        let _ = saved.update(Message::Save);
        let mut opened = state();
        let _ = opened.update(Message::Welcome(welcome::Message::ProjectChosen(Some(
            project.file.clone(),
        ))));

        assert_eq!(opened.error(), None);
        assert_eq!(opened.project(), Some(&project));
        // An analyzed roll only renders its thumbnails.
        assert_eq!(opened.destination(), Destination::Analysis);
        assert_eq!(
            opened.settings().recent_projects,
            std::slice::from_ref(&project.file)
        );
        assert_eq!(
            saved.settings().recent_projects,
            std::slice::from_ref(&project.file)
        );
        std::fs::remove_dir_all(project.file.parent().unwrap()).unwrap();
    }

    #[test]
    fn only_the_last_change_is_auto_saved() {
        let project = analyzed_project("auto-save");
        let mut state = state();
        state.project = Some(project.clone());

        let _ = state.roll_changed();
        let first = state.save_generation;
        let _ = state.roll_changed();
        let _ = state.update(Message::AutoSave(first));
        assert!(!project.file.exists(), "an older change must not save");

        let _ = state.update(Message::AutoSave(state.save_generation));
        assert!(project.file.exists());
        assert!(!state.unsaved);
        std::fs::remove_dir_all(project.file.parent().unwrap()).unwrap();
    }

    /// A state on the roll grid with an unsaved change and auto-save off.
    fn unsaved_state(name: &str) -> (State, Project) {
        let project = analyzed_project(name);
        let mut state = state();
        state.settings.auto_save = false;
        state.project = Some(project.clone());
        state.navigate(Destination::RollGrid);
        let _ = state.roll_changed();
        (state, project)
    }

    #[test]
    fn close_with_unsaved_changes_waits_for_the_answer() {
        let (mut state, project) = unsaved_state("ask");

        let _ = state.update(Message::AutoSave(state.save_generation));
        let _ = state.update(Message::RollGrid(roll_grid::Message::CloseRoll));

        assert_eq!(state.destination(), Destination::RollGrid);
        assert!(!project.file.exists());
        let _ = state.update(Message::UnsavedAnswered(
            Leave::CloseRoll,
            SaveChoice::Cancel,
        ));
        assert_eq!(state.destination(), Destination::RollGrid);
        assert!(state.unsaved);
        std::fs::remove_dir_all(project.file.parent().unwrap()).unwrap();
    }

    #[test]
    fn save_answer_saves_then_closes_the_roll() {
        let (mut state, project) = unsaved_state("answer-save");

        let _ = state.update(Message::UnsavedAnswered(Leave::CloseRoll, SaveChoice::Save));

        assert!(project.file.exists());
        assert!(!state.unsaved);
        assert_eq!(state.destination(), Destination::Welcome);
        std::fs::remove_dir_all(project.file.parent().unwrap()).unwrap();
    }

    #[test]
    fn discard_answer_closes_without_save() {
        let (mut state, project) = unsaved_state("answer-discard");

        let _ = state.update(Message::UnsavedAnswered(
            Leave::CloseRoll,
            SaveChoice::Discard,
        ));

        assert!(!project.file.exists());
        assert_eq!(state.destination(), Destination::Welcome);
        std::fs::remove_dir_all(project.file.parent().unwrap()).unwrap();
    }

    #[test]
    fn close_with_auto_save_saves_without_asking() {
        let (mut state, project) = unsaved_state("auto-close");
        state.settings.auto_save = true;

        let _ = state.update(Message::RollGrid(roll_grid::Message::CloseRoll));

        assert!(project.file.exists());
        assert_eq!(state.destination(), Destination::Welcome);
        std::fs::remove_dir_all(project.file.parent().unwrap()).unwrap();
    }

    #[test]
    fn dropped_project_file_opens_the_project() {
        let project = analyzed_project("drop");
        inverso_project::save(&project.roll, &project.file).unwrap();
        let mut state = state();

        let _ = state.update(Message::FileDropped(project.file.clone()));

        assert_eq!(state.project(), Some(&project));
        assert_eq!(state.destination(), Destination::Analysis);
        std::fs::remove_dir_all(project.file.parent().unwrap()).unwrap();
    }

    #[test]
    fn invalid_project_file_shows_an_error() {
        let project = analyzed_project("invalid");
        std::fs::write(&project.file, "not a project").unwrap();
        let mut state = state();

        let _ = state.update(Message::FileDropped(project.file.clone()));

        assert!(state.error().is_some());
        assert_eq!(state.destination(), Destination::Welcome);
        assert!(state.project().is_none());
        std::fs::remove_dir_all(project.file.parent().unwrap()).unwrap();
    }
}
