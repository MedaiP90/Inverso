//! Print view: one photo of a session, large, with zoom and pan. The side panel
//! holds the film and print controls of this photo. The image shows only the
//! colors of the print: it has no grain and no halation. "Preview effects" adds
//! them to the visible area, also after a zoom or a pan. "Photo" shows the
//! digital photo in its place, to compare the two. "Crop" shows the full print,
//! upright as the camera wrote it, with the crop overlay.

mod crop;
mod effects;

use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::Duration;

use iced::futures::channel::oneshot;
use iced::keyboard::{self, Key, key::Named};
use iced::widget::{
    button, center, column, container, image, row, scrollable, sensor, space, stack, text,
};
use iced::{Center, Element, Fill, Size, Task};
use inverso_core::LinearImage;
use inverso_engine::{
    Backend, LutSize, OutputColorSpace, PrintSettings, RenderSize, SessionEngine,
};
use inverso_project::{PhotoGeometry, PrintSession, SessionPhoto, SessionSettings};

use self::crop::Aspect;
use self::effects::{EffectsPreview, visible_part};
use super::print_controls::{self, Change, Values};
use super::viewer::{self, PANEL_WIDTH, PREVIEW_LONG_SIDE, Picture, turned_size};
use super::{Action, Destination, error_text, export};
use crate::edit::Turn;
use crate::preview::encoded_to_rgba;
use crate::session_edit::SessionCommand;
use crate::theme::{
    self, Icon, MUTED, icon, icon_button, icon_only_button, readout, section_label,
    wide_icon_button,
};
use crate::widgets::{CropEvent, CropOverlay, Failure, GpuPicture, GpuViewEvent, Viewport};

/// The key that changes between the digital photo and the print.
const COMPARE_KEY: &str = "b";
/// Width of the switch between the crop, the photo, and the print.
const STAGE_WIDTH: f32 = 210.0;
/// Time without a zoom or a pan before the effects render again. The engine
/// cannot stop a render on the CPU, so a render must not start for each step.
const VIEW_SETTLE_TIME: Duration = Duration::from_millis(150);

/// The next revision. No two screens share a revision, so a late image of a
/// closed screen never counts as an image of the open one.
static NEXT_REVISION: AtomicU64 = AtomicU64::new(0);

fn next_revision() -> u64 {
    NEXT_REVISION.fetch_add(1, Ordering::Relaxed)
}

/// What the image shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// The full print without the user geometry, with the crop overlay.
    Crop,
    /// The digital photo without the film and the paper.
    Photo,
    Print,
}

/// An image that the view asks the engine for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Request {
    photo: usize,
    stage: Stage,
    full_resolution: bool,
    lut_size: LutSize,
    /// Larger after each change of the photo.
    revision: u64,
}

/// A rendered image, ready for display.
#[derive(Clone, Debug)]
pub struct Shown {
    request: Request,
    picture: Picture,
    /// Size of the image at full resolution, in pixels of the photo.
    size: Size,
}

#[derive(Debug)]
pub struct State {
    session: PrintSession,
    engine: SessionEngine,
    /// The last image that the user asked for.
    wanted: Request,
    /// A request that waits for the running render.
    queued: Option<Request>,
    /// At most one render runs, so fast photo changes do not decode many
    /// photos at the same time.
    running: Option<Request>,
    /// Images of an older revision do not show. During a drag this is the
    /// first step of the drag, so the image follows the control.
    oldest_usable: u64,
    /// The user moves a control.
    dragging: bool,
    /// The image on screen. It stays until the next one is ready.
    shown: Option<Shown>,
    /// The visible area with all effects, over the image on screen.
    effects: EffectsPreview,
    /// Size of the area that shows the image.
    image_area: Size,
    viewport: Viewport,
    overlay: CropOverlay,
    aspect: Aspect,
    grid: bool,
    /// Text of the rotation field, in degrees.
    rotation: String,
    controls: print_controls::State,
    /// Copied settings exist, so "Paste settings" can work.
    can_paste: bool,
    /// The last export was not in sRGB, so its colors can differ from the screen.
    exports_other_colors: bool,
    /// The GPU setting selected a GPU.
    gpu: bool,
    /// The window renderer is `wgpu`, so the print can show on the GPU.
    wgpu_renderer: bool,
    /// Why the GPU view failed; then the print uses the `image` path.
    gpu_view_failure: Failure,
}

#[derive(Debug, Clone)]
pub enum Message {
    BackToGrid,
    Previous,
    Next,
    Fit,
    ActualPixels,
    ViewportChanged(Viewport),
    /// The area that shows the image has this size now.
    ImageAreaResized(Size),
    /// Shows the visible area with all effects.
    PreviewEffects,
    EffectsRendered(effects::Request, Result<effects::Rendered, String>),
    Rendered(Request, Result<Shown, String>),
    /// The window GPU cannot draw the print: the reason.
    GpuViewFailed(String),
    /// Something else failed: the text for the banner.
    Failed(String),
    Keyboard(keyboard::Event),
    CopySettings,
    PasteSettings,
    ResetPhoto,
    StageSelected(Stage),
    Crop(CropEvent),
    AspectSelected(Aspect),
    GridToggled(bool),
    RotationInput(String),
    RotationSubmitted,
    /// Adds this number of degrees to the rotation.
    RotationStep(f32),
    /// Removes the crop and its rotation.
    ResetCrop,
    /// Changes the orientation of the photo on screen.
    Orient(Turn),
    Controls(print_controls::Message),
}

impl State {
    /// Makes the screen for the photo at `photo` of `session` and starts the
    /// render of its preview.
    pub fn open(
        session: PrintSession,
        photo: usize,
        engine: &SessionEngine,
        wgpu_renderer: bool,
    ) -> (Self, Task<Message>) {
        let revision = next_revision();
        let wanted = Request {
            photo,
            stage: Stage::Print,
            full_resolution: false,
            lut_size: LutSize::Fine,
            revision,
        };
        let mut state = Self {
            exports_other_colors: exports_other_colors(&session),
            session,
            engine: engine.for_screen(),
            wanted,
            queued: None,
            running: None,
            oldest_usable: revision,
            dragging: false,
            shown: None,
            effects: EffectsPreview::default(),
            image_area: Size::ZERO,
            viewport: Viewport::fit(),
            overlay: CropOverlay::default(),
            aspect: Aspect::default(),
            grid: false,
            rotation: String::new(),
            controls: print_controls::State::default(),
            can_paste: false,
            gpu: engine.backend().gpu().is_some(),
            wgpu_renderer,
            gpu_view_failure: Failure::default(),
        };
        let task = state.ask(wanted);
        (state, task)
    }

    /// Runs the next images and the next effects on `backend`. A render that
    /// already runs keeps its backend.
    pub fn set_backend(&mut self, backend: Backend) {
        self.gpu = backend.gpu().is_some();
        self.engine = std::mem::take(&mut self.engine).with_backend(backend);
    }

    /// Takes the window renderer: `true` for `wgpu`. The next image uses it.
    pub fn set_wgpu_renderer(&mut self, wgpu: bool) {
        self.wgpu_renderer = wgpu;
    }

    /// Turns the "Paste settings" button on or off.
    pub fn set_can_paste(&mut self, can_paste: bool) {
        self.can_paste = can_paste;
    }

    /// Takes the session after an edit. If the edit changed the photo on screen,
    /// its image renders again; the old image stays until then. `dragging` tells
    /// that the edit is one step of a drag.
    pub fn set_session(
        &mut self,
        session: &PrintSession,
        affected: &[usize],
        dragging: bool,
    ) -> Task<Message> {
        let old = self.settings();
        let old_geometry = self.photo().map(|photo| photo.geometry);
        self.session.clone_from(session);
        self.exports_other_colors = exports_other_colors(session);
        // `affected` does not have a photo whose effects alone changed.
        let new_geometry = self.photo().map(|photo| photo.geometry);
        if (&old, old_geometry) != (&self.settings(), new_geometry) {
            self.effects.drop_all();
        }
        if !affected.contains(&self.wanted.photo) {
            // An edit of other photos can end a drag of this photo.
            return if dragging {
                Task::none()
            } else {
                self.end_drag()
            };
        }
        self.sync_crop();
        let drag_starts = dragging && !self.dragging;
        self.dragging = dragging;
        // The overlay shows a new crop, so a crop drag waits for no render.
        if self.wanted.stage == Stage::Crop && old == self.settings() {
            return Task::none();
        }
        let revision = next_revision();
        if drag_starts || !dragging {
            self.oldest_usable = revision;
        }
        let lut_size = match (old, self.settings()) {
            (Some(old), Some(new)) if dragging && needs_new_lut(&old.print, &new.print) => {
                LutSize::Live
            }
            _ if dragging => self.wanted.lut_size,
            _ => LutSize::Fine,
        };
        self.ask(Request {
            lut_size,
            revision,
            ..self.wanted
        })
    }

    /// The user stopped a control: asks for the exact colors if the image has a
    /// fast LUT.
    pub fn end_drag(&mut self) -> Task<Message> {
        self.dragging = false;
        self.oldest_usable = self.wanted.revision;
        if self.wanted.lut_size == LutSize::Fine {
            return Task::none();
        }
        self.ask(Request {
            lut_size: LutSize::Fine,
            ..self.wanted
        })
    }

    /// Mirrors and turns the image if it shows one of `photos`, until its new
    /// render is ready.
    pub fn turn_preview(&mut self, photos: &[usize], mirror: bool, quarter_turns: u8) {
        let Some(shown) = self.shown.as_mut().filter(|shown| {
            shown.request.stage != Stage::Crop && photos.contains(&shown.request.photo)
        }) else {
            return;
        };
        shown.picture = shown.picture.turned(mirror, quarter_turns);
        shown.size = turned_size(shown.size, quarter_turns);
    }

    pub fn update(&mut self, message: Message) -> Action<Message> {
        let photo = self.wanted.photo;
        match message {
            Message::BackToGrid => Action::Navigate(Destination::SessionGrid),
            Message::Previous => Action::Run(self.go_to_photo(photo.checked_sub(1))),
            Message::Next => Action::Run(self.go_to_photo(Some(photo + 1))),
            Message::Fit => Action::Run(self.set_viewport(Viewport::fit())),
            Message::ActualPixels => Action::Run(self.set_viewport(self.viewport.actual_pixels())),
            Message::ViewportChanged(viewport) => Action::Run(self.set_viewport(viewport)),
            Message::ImageAreaResized(size) => {
                self.image_area = size;
                Action::Run(self.follow_view())
            }
            Message::PreviewEffects => Action::Run(self.preview_effects(Duration::ZERO)),
            Message::EffectsRendered(request, result) => {
                // The user must know about a GPU failure also when nobody needs
                // the picture any more.
                let notice = result
                    .as_ref()
                    .ok()
                    .and_then(|rendered| rendered.gpu_notice.clone());
                let message = self.effects.finish(request, result).or(notice);
                let task = self.start_effects();
                match message {
                    Some(message) => run_with_error(task, message),
                    None => Action::Run(task),
                }
            }
            Message::Rendered(request, result) => self.finish(request, result),
            Message::GpuViewFailed(text) => {
                // The print renders again, on the `image` path.
                self.queued = Some(self.wanted);
                run_with_error(self.start_queued(), text)
            }
            Message::Failed(text) => Action::Error(text),
            Message::Keyboard(event) => self.key(event),
            Message::CopySettings => Action::CopySettings(photo),
            Message::PasteSettings => Action::PasteSettings(vec![photo]),
            Message::ResetPhoto => Action::ResetFrames(vec![photo]),
            Message::StageSelected(stage) => Action::Run(self.change_image(photo, stage)),
            Message::Crop(CropEvent::Changed(crop)) => Action::DragSession(self.crop_command(crop)),
            Message::Crop(CropEvent::Released) => Action::DragEnd,
            Message::AspectSelected(aspect) => self.set_aspect(aspect),
            Message::GridToggled(grid) => {
                self.grid = grid;
                self.overlay.set_grid(grid);
                Action::None
            }
            Message::RotationInput(value) => {
                self.rotation = value;
                Action::None
            }
            Message::RotationSubmitted => self.set_rotation(self.rotation.trim().parse().ok()),
            Message::RotationStep(step) => {
                let angle = self.crop().map(|crop| viewer::rotation_after(crop, step));
                self.set_rotation(angle)
            }
            Message::ResetCrop => {
                Action::EditSession(self.crop_command(viewer::crop_of(None, 0.0)))
            }
            // The crop stage does not show the turn, so a key must not change it.
            Message::Orient(_) if self.wanted.stage == Stage::Crop => Action::None,
            Message::Orient(turn) => Action::Orient(vec![photo], turn),
            Message::Controls(message) => self
                .controls
                .update(message)
                .map_or(Action::None, |change| self.change(change)),
        }
    }

    /// The edit of the photo on screen for `change` of a control.
    fn change(&self, change: Change) -> Action<Message> {
        let (session, photo) = (&self.session, self.wanted.photo);
        match change {
            Change::Set(values) => {
                Action::EditSession(SessionCommand::set_photo(session, photo, &values))
            }
            Change::Drag(values) => {
                Action::DragSession(SessionCommand::set_photo(session, photo, &values))
            }
            Change::DragEnd => Action::DragEnd,
            Change::Clear(value) => {
                Action::EditSession(SessionCommand::clear_photo_value(session, photo, value))
            }
            Change::ApplyToSession(value) => {
                SessionCommand::apply_to_session(session, photo, value)
                    .map_or(Action::None, Action::EditSession)
            }
        }
    }

    fn key(&mut self, event: keyboard::Event) -> Action<Message> {
        let named = match event {
            keyboard::Event::KeyPressed {
                key: Key::Character(character),
                modifiers,
                ..
            } if !modifiers.command() && character.eq_ignore_ascii_case(COMPARE_KEY) => {
                let stage = match self.wanted.stage {
                    Stage::Photo => Stage::Print,
                    Stage::Print | Stage::Crop => Stage::Photo,
                };
                return self.update(Message::StageSelected(stage));
            }
            // The arrow keys and Ctrl with the mouse wheel move a slider without
            // a release message.
            keyboard::Event::KeyReleased { .. } => return Action::DragEnd,
            keyboard::Event::KeyPressed {
                key: Key::Named(named),
                ..
            } => named,
            _ => return Action::None,
        };
        match named {
            Named::ArrowLeft => self.update(Message::Previous),
            Named::ArrowRight => self.update(Message::Next),
            Named::Escape if self.controls.is_list_open() => {
                self.update(Message::Controls(print_controls::Message::ListClosed))
            }
            Named::Escape => self.update(Message::BackToGrid),
            _ => Action::None,
        }
    }

    fn photo(&self) -> Option<&SessionPhoto> {
        self.session.photos.get(self.wanted.photo)
    }

    /// The settings that print the photo on screen.
    fn settings(&self) -> Option<SessionSettings> {
        let photo = self.photo()?;
        Some(self.session.effective_settings(photo))
    }

    /// The window GPU converts and draws the print. Else the engine converts it
    /// on the CPU and the `image` widget shows it.
    fn uses_gpu_view(&self) -> bool {
        self.gpu && self.wgpu_renderer && self.gpu_view_failure.get().is_none()
    }

    /// Shows the preview of another photo. `None` or an index past the last
    /// photo changes nothing.
    fn go_to_photo(&mut self, photo: Option<usize>) -> Task<Message> {
        match photo.filter(|&photo| photo < self.session.photos.len()) {
            Some(photo) => self.change_image(photo, self.wanted.stage),
            None => Task::none(),
        }
    }

    /// Asks for `stage` of `photo`. The new revision drops a running render of
    /// the same image, because edits since its start asked for no render.
    fn change_image(&mut self, photo: usize, stage: Stage) -> Task<Message> {
        self.effects.drop_all();
        let revision = next_revision();
        self.oldest_usable = revision;
        self.ask(Request {
            photo,
            stage,
            full_resolution: false,
            lut_size: LutSize::Fine,
            revision,
        })
    }

    /// Keeps the new zoom and pan. From 100% the view asks for the full
    /// resolution, because the preview has fewer pixels than the screen.
    fn set_viewport(&mut self, viewport: Viewport) -> Task<Message> {
        let is_moved = viewport != self.viewport;
        self.viewport = viewport;
        let effects = if is_moved {
            self.follow_view()
        } else {
            Task::none()
        };
        if let Some(size) = self.full_size() {
            self.overlay.set_viewport(viewport, size);
        }
        let actual_size = viewport.chosen_scale().is_some_and(|scale| scale >= 1.0);
        if actual_size && !self.wanted.full_resolution && !self.uses_gpu_view() {
            let image = self.ask(Request {
                full_resolution: true,
                ..self.wanted
            });
            return Task::batch([effects, image]);
        }
        effects
    }

    /// Renders the effects again for the new visible area, if they are on. The
    /// old part stays on screen until the new one is ready.
    fn follow_view(&mut self) -> Task<Message> {
        if self.effects.is_active() {
            self.preview_effects(VIEW_SETTLE_TIME)
        } else {
            Task::none()
        }
    }

    /// Size of the print on screen, in pixels; `None` if the image is not the
    /// print of this photo with its last geometry.
    fn print_size(&self) -> Option<Size> {
        let shown = self.shown.as_ref()?;
        let is_print = self.wanted.stage == Stage::Print
            && shown.request.stage == Stage::Print
            && shown.request.photo == self.wanted.photo
            && shown.request.revision == self.wanted.revision;
        is_print.then_some(shown.size)
    }

    /// Asks for the visible area with all effects, at the zoom on screen. The
    /// render starts after `delay`.
    fn preview_effects(&mut self, delay: Duration) -> Task<Message> {
        let Some(size) = self.print_size() else {
            return Task::none();
        };
        let Some(part) = visible_part(self.viewport, self.image_area, size) else {
            return Task::none();
        };
        self.effects.ask(effects::Request {
            photo: self.wanted.photo,
            part,
            scale: self.viewport.scale(self.image_area, size),
            delay,
            revision: next_revision(),
        });
        self.start_effects()
    }

    /// Starts the render of the visible area with all effects, if the user waits
    /// for one and no other one runs.
    fn start_effects(&mut self) -> Task<Message> {
        let Some((request, cancel)) = self.effects.start() else {
            return Task::none();
        };
        let (engine, session) = (self.engine.clone(), self.session.clone());
        in_background(
            move || {
                let effects::Request {
                    photo,
                    part,
                    scale,
                    delay,
                    ..
                } = request;
                thread::sleep(delay);
                if cancel.load(Ordering::Relaxed) {
                    return Err("the view moved again".to_owned());
                }
                let view = engine
                    .effects_view(&session, photo, part, scale, &cancel)
                    .map_err(error_text)?;
                Ok(effects::Rendered {
                    part: view.part,
                    picture: image_handle(&view.picture),
                    gpu_notice: view.gpu_notice.map(|notice| notice.text().to_owned()),
                })
            },
            move |result| Message::EffectsRendered(request, result),
        )
    }

    /// Asks for an image. It starts now if no render runs, else after the
    /// running render; an older waiting request is dropped.
    fn ask(&mut self, request: Request) -> Task<Message> {
        self.wanted = request;
        self.queued = (self.running != Some(request)).then_some(request);
        self.start_queued()
    }

    fn start_queued(&mut self) -> Task<Message> {
        if self.running.is_some() {
            return Task::none();
        }
        let Some(request) = self.queued.take() else {
            return Task::none();
        };
        self.running = Some(request);
        let (engine, session) = (self.engine.clone(), self.session.clone());
        let gpu_view = self.uses_gpu_view();
        in_background(
            move || render_image(&engine, &session, request, gpu_view),
            move |result| Message::Rendered(request, result),
        )
    }

    /// Shows a finished render if it is still usable. Then starts the waiting
    /// request.
    fn finish(&mut self, request: Request, result: Result<Shown, String>) -> Action<Message> {
        if self.running == Some(request) {
            self.running = None;
        }
        let task = self.start_queued();
        if !self.is_usable(request) {
            return Action::Run(task);
        }
        match result {
            Ok(shown) => {
                self.show(shown);
                Action::Run(task)
            }
            Err(error) => {
                // The image of another photo must not look like this photo.
                self.shown = self
                    .shown
                    .take()
                    .filter(|old| old.request.photo == request.photo);
                run_with_error(task, error)
            }
        }
    }

    /// The image of `request` shows the photo on screen with values that are not
    /// too old. During a drag, an image of an older step shows, because the user
    /// moves the control faster than the images are ready.
    fn is_usable(&self, request: Request) -> bool {
        request.photo == self.wanted.photo
            && request.stage == self.wanted.stage
            && request.revision >= self.oldest_usable
    }

    /// Puts `shown` on screen. A new photo starts at the fit zoom, and so does
    /// the change between the crop and the other two, which show another part.
    fn show(&mut self, shown: Shown) {
        let area = |request: Request| (request.photo, request.stage == Stage::Crop);
        let old = self.shown.as_ref().map(|old| area(old.request));
        if old != Some(area(shown.request)) {
            self.viewport = Viewport::fit();
        }
        self.shown = Some(shown);
        self.sync_crop();
    }

    pub fn view(&self) -> Element<'_, Message> {
        let body = row![self.image_area(), viewer::panel_divider(), self.panel()].height(Fill);
        column![self.top_bar(), body].into()
    }

    fn image_area(&self) -> Element<'_, Message> {
        let content = match &self.shown {
            None if self.running.is_some() => space().into(),
            None => center(text("No image.")).into(),
            Some(shown) => {
                let image = shown
                    .picture
                    .view(shown.size, self.viewport, &self.gpu_view_failure)
                    .map(|event| match event {
                        GpuViewEvent::Viewport(viewport) => Message::ViewportChanged(viewport),
                        GpuViewEvent::Failed(error) => Message::GpuViewFailed(error),
                    });
                let overlay = self
                    .full_size()
                    .map(|_| self.overlay.view().map(Message::Crop));
                stack![
                    image,
                    self.effects.view(shown.size, self.viewport),
                    overlay,
                    viewer::zoom_badge(self.viewport),
                    labels(
                        shown.request.stage,
                        self.effects.is_shown(),
                        self.exports_other_colors
                    )
                ]
                .into()
            }
        };
        sensor(viewer::image_surround(content, self.loading_text()))
            .on_show(Message::ImageAreaResized)
            .on_resize(Message::ImageAreaResized)
            .into()
    }

    /// What the user waits for; `None` for a render after an edit, so the
    /// image stays clear while a control moves.
    fn loading_text(&self) -> Option<String> {
        if self.effects.is_pending() {
            return Some("Rendering effects…".to_owned());
        }
        self.running?;
        let shown = self.shown.as_ref().map(|shown| shown.request);
        if shown.is_none_or(|shown| shown.photo != self.wanted.photo) {
            return Some(format!("Loading photo {}…", self.wanted.photo + 1));
        }
        (self.wanted.full_resolution && shown.is_some_and(|shown| !shown.full_resolution))
            .then(|| "Loading full resolution…".to_owned())
    }

    /// Back to the session at the left, the photo counter in the center, and the
    /// settings actions at the right.
    fn top_bar(&self) -> Element<'_, Message> {
        let count = self.session.photos.len();
        let index = self.wanted.photo;
        let file_name = self.photo().and_then(|photo| photo.path.file_name());
        let counter = row![
            button(icon(Icon::ChevronLeft))
                .on_press_maybe((index > 0).then_some(Message::Previous)),
            readout(format!("{:02}", index + 1), 26.0),
            button(icon(Icon::ChevronRight))
                .on_press_maybe((index + 1 < count).then_some(Message::Next)),
            text(format!("of {count}")).size(12).color(MUTED),
            text(file_name.unwrap_or_default().to_string_lossy()).size(12),
        ]
        .spacing(10)
        .align_y(Center);
        let is_changed = self
            .photo()
            .is_some_and(|photo| !photo.overrides.is_empty());
        let segment = |label, stage| {
            theme::segment(
                label,
                self.wanted.stage == stage,
                Message::StageSelected(stage),
            )
        };
        let stage = row![
            segment("Crop", Stage::Crop),
            segment("Photo", Stage::Photo),
            segment("Print", Stage::Print),
        ]
        .spacing(4)
        .width(STAGE_WIDTH);
        let actions = row![
            stage,
            icon_only_button(Icon::Copy, "Copy settings", Message::CopySettings),
            icon_only_button(
                Icon::ClipboardPaste,
                "Paste settings",
                self.can_paste.then_some(Message::PasteSettings),
            ),
            icon_only_button(
                Icon::RotateCcw,
                "Reset to the session settings",
                is_changed.then_some(Message::ResetPhoto),
            ),
        ]
        .spacing(6);
        let back = icon_button(Icon::ArrowLeft, "Session", Some(Message::BackToGrid));
        let bar = row![
            container(back).align_left(Fill),
            counter,
            container(actions).align_right(Fill),
        ]
        .align_y(Center);
        theme::top_bar(bar)
    }

    /// The zoom, the orientation, the film and print controls, and the crop of
    /// the photo. An open list replaces them.
    fn panel(&self) -> Element<'_, Message> {
        let Some((photo, settings)) = self.photo().zip(self.settings()) else {
            return space().into();
        };
        let values = Values::Photo {
            settings: &settings,
            own: &photo.overrides,
        };
        if let Some(list) = self.controls.open_list(values) {
            return container(list.map(Message::Controls))
                .width(PANEL_WIDTH)
                .height(Fill)
                .into();
        }
        let can_preview_effects =
            settings.print.effects && self.print_size().is_some() && !self.effects.is_active();
        let zoom = row![
            wide_icon_button(Icon::Scan, "Fit", Some(Message::Fit)),
            wide_icon_button(Icon::ZoomIn, "100%", Some(Message::ActualPixels)),
        ]
        .spacing(8);
        let content = column![
            section_label("View"),
            zoom,
            text("B: change between the digital photo and the print.").size(12),
            theme::rule(),
            section_label("Orientation"),
            self.orientation_controls(),
            theme::rule(),
            print_controls::sections(values).map(Message::Controls),
            wide_icon_button(
                Icon::Sparkles,
                "Preview effects",
                can_preview_effects.then_some(Message::PreviewEffects),
            ),
            theme::rule(),
            section_label("Crop"),
            self.crop_controls(),
        ]
        .spacing(14)
        .padding(20)
        .width(PANEL_WIDTH);
        scrollable(content).into()
    }

    /// The crop stage shows the photo without its turn, so there these buttons
    /// would show no change.
    fn orientation_controls(&self) -> Element<'_, Message> {
        let controls = viewer::orientation_controls(Message::Orient);
        if self.wanted.stage != Stage::Crop {
            return controls;
        }
        theme::locked(
            controls,
            "The turn shows on the print.",
            "Switch to Print",
            Message::StageSelected(Stage::Print),
        )
    }
}

/// What the image is, and how it is different from an export, at its top left.
fn labels<'a>(
    stage: Stage,
    with_effects: bool,
    exports_other_colors: bool,
) -> Element<'a, Message> {
    let content = if with_effects {
        "With effects"
    } else {
        "Colors only"
    };
    let labels = match stage {
        Stage::Photo => row![viewer::badge(text("Digital photo"))],
        Stage::Crop | Stage::Print => row![
            viewer::badge(text(content)),
            exports_other_colors.then(|| viewer::badge(text("Preview in sRGB"))),
        ],
    };
    container(labels.spacing(6)).padding(8).into()
}

#[cfg(test)]
impl State {
    pub fn backend(&self) -> &Backend {
        self.engine.backend()
    }
}

/// Runs `task` and shows `error` in the banner.
fn run_with_error(task: Task<Message>, error: String) -> Action<Message> {
    Action::Run(Task::batch([task, Task::done(Message::Failed(error))]))
}

/// The last export of `session` was not in sRGB.
fn exports_other_colors(session: &PrintSession) -> bool {
    let table = session.last_export.as_ref();
    table
        .and_then(export::last_color_space)
        .is_some_and(|space| space != OutputColorSpace::Srgb)
}

/// A change from `old` to `new` needs a new LUT. Exposure, temperature, and tint
/// change the light before the film, so they do not.
fn needs_new_lut(old: &PrintSettings, new: &PrintSettings) -> bool {
    let with_same_light = PrintSettings {
        exposure: old.exposure,
        temperature: old.temperature,
        tint: old.tint,
        ..new.clone()
    };
    with_same_light != *old
}

/// Runs `work` on its own thread, because the CPU work must not block the async
/// executor of the window. `to_message` gets the result.
fn in_background<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
    to_message: impl Fn(Result<T, String>) -> Message + Send + 'static,
) -> Task<Message> {
    let (sender, receiver) = oneshot::channel();
    thread::spawn(move || _ = sender.send(work()));
    Task::perform(receiver, move |result| {
        let result = result.unwrap_or_else(|_| Err("the render stopped unexpectedly".to_owned()));
        to_message(result)
    })
}

/// Makes the image of `request`. With `gpu_view`, the window GPU converts it at
/// full size, so the image is not converted here.
fn render_image(
    engine: &SessionEngine,
    session: &PrintSession,
    request: Request,
    gpu_view: bool,
) -> Result<Shown, String> {
    let size = if request.full_resolution || gpu_view {
        RenderSize::Full
    } else {
        RenderSize::LongSide(PREVIEW_LONG_SIDE)
    };
    let view = match request.stage {
        Stage::Photo => engine.digital_view(session, request.photo, size),
        Stage::Print => engine.view(session, request.photo, size, request.lut_size),
        Stage::Crop => {
            let mut session = session.clone();
            if let Some(photo) = session.photos.get_mut(request.photo) {
                photo.geometry = PhotoGeometry::default();
            }
            engine.view(&session, request.photo, size, request.lut_size)
        }
    }
    .map_err(error_text)?;
    let picture = if gpu_view {
        Picture::Gpu(GpuPicture::of_print(&view))
    } else {
        Picture::Image(image_handle(&view.render()))
    };
    Ok(Shown {
        request,
        picture,
        size: Size::new(view.full_width as f32, view.full_height as f32),
    })
}

/// The image of encoded values for the window.
fn image_handle(encoded: &LinearImage) -> image::Handle {
    let rgba = encoded_to_rgba(encoded);
    image::Handle::from_rgba(rgba.width, rgba.height, rgba.pixels)
}

#[cfg(test)]
mod tests;
