//! Single-frame view: one frame of the analyzed roll, large, with zoom and
//! pan. "After" shows the positive. "Before" shows the negative after the
//! flat field, not cropped, with the crop overlay: there the user edits the
//! crop and the rotation. The full scan shows what the crop can include.

use std::thread;

use iced::futures::channel::oneshot;
use iced::keyboard::{self, Key, key::Named};
use iced::widget::{
    button, center, column, container, image, row, scrollable, space, stack, text, text_input,
    toggler,
};
use iced::{Color, Element, Length, Point, Rectangle, Size, Task, Theme, border};
use inverso_engine::{Engine, RenderSize, effective_params, format_aspect_ratio};
use inverso_project::{Frame, NormRect, Roll};

use super::roll_grid::check_reason;
use super::{Action, Destination, error_text};
use crate::edit::Command;
use crate::preview::{encoded_to_rgba, to_rgba_preview};
use crate::widgets::{Crop, CropEvent, CropOverlay, ImageView, Viewport, rotate_inside};

/// Long side of the preview render in pixels: sharp on a large screen and
/// fast enough to render while the user waits.
const PREVIEW_LONG_SIDE: usize = 1600;
/// Width of the side panel in logical pixels.
const PANEL_WIDTH: f32 = 220.0;
/// Step of the "−" and "+" buttons of the rotation, in degrees.
const ROTATION_STEP: f32 = 0.05;
/// Step of the "−" and "+" buttons of the margin, as a share of the size.
const MARGIN_STEP: f32 = 0.001;
/// Largest margin on each side, as in the roll settings.
const MAX_MARGIN: f32 = 0.2;

/// The processing stage that the view shows.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Stage {
    /// The negative after the flat field, full scan.
    Before,
    /// The converted and cropped positive.
    After,
}

/// An image that the view asks the engine for.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Request {
    frame: usize,
    stage: Stage,
    full_resolution: bool,
}

/// A rendered image, ready for display.
#[derive(Clone, Debug)]
pub struct Shown {
    request: Request,
    handle: image::Handle,
    /// Size of the image at full resolution, in scan pixels.
    size: Size,
}

#[derive(Debug)]
pub struct State {
    roll: Roll,
    /// One engine for all renders, so it keeps the flat field of the roll.
    engine: Engine,
    /// The last image that the user asked for.
    wanted: Request,
    /// A request that waits for the running render.
    queued: Option<Request>,
    /// At most one render runs, so fast frame changes do not decode many
    /// scans at the same time.
    running: Option<Request>,
    /// The image on screen. It stays until the next one is ready.
    shown: Option<Shown>,
    viewport: Viewport,
    overlay: CropOverlay,
    grid: bool,
    /// A crop resize keeps the aspect ratio of the format.
    lock_aspect: bool,
    /// Text of the rotation field, in degrees.
    rotation: String,
    /// Text of the margin field, in percent.
    margin: String,
    /// Copied settings exist, so "Paste" can work.
    can_paste: bool,
}

#[derive(Debug, Clone)]
pub enum Message {
    BackToGrid,
    Previous,
    Next,
    BeforeToggled(bool),
    GridToggled(bool),
    Fit,
    ActualPixels,
    ViewportChanged(Viewport),
    Rendered(Request, Result<Shown, String>),
    Keyboard(keyboard::Event),
    CopySettings,
    PasteSettings,
    ResetToAutomatic,
    ApplyToRoll,
    Crop(CropEvent),
    AspectLockToggled(bool),
    RotationInput(String),
    RotationSubmitted,
    /// Adds this number of degrees to the rotation.
    RotationStep(f32),
    MarginInput(String),
    MarginSubmitted,
    /// Adds this share to the margin.
    MarginStep(f32),
    /// Accepts the detected crop of a frame with a "Check" badge.
    AcceptDetection,
}

impl State {
    /// Makes the screen for the frame at `frame` of the analyzed `roll` and
    /// starts the render of its preview.
    pub fn open(roll: Roll, frame: usize) -> (Self, Task<Message>) {
        let mut overlay = CropOverlay::default();
        overlay.set_aspect(format_aspect_ratio(roll.format), true);
        let wanted = Request {
            frame,
            stage: Stage::After,
            full_resolution: false,
        };
        let mut state = Self {
            roll,
            engine: Engine::default(),
            wanted,
            queued: None,
            running: None,
            shown: None,
            viewport: Viewport::fit(),
            overlay,
            grid: false,
            lock_aspect: true,
            rotation: String::new(),
            margin: String::new(),
            can_paste: false,
        };
        let task = state.ask(wanted);
        (state, task)
    }

    pub fn update(&mut self, message: Message) -> Action<Message> {
        let task = match message {
            Message::BackToGrid => return Action::Navigate(Destination::RollGrid),
            Message::Previous => self.go_to_frame(self.wanted.frame.checked_sub(1)),
            Message::Next => self.go_to_frame(Some(self.wanted.frame + 1)),
            Message::BeforeToggled(before) => {
                let stage = if before { Stage::Before } else { Stage::After };
                self.ask(Request {
                    stage,
                    full_resolution: false,
                    ..self.wanted
                })
            }
            Message::GridToggled(grid) => {
                self.grid = grid;
                self.overlay.set_grid(grid);
                Task::none()
            }
            Message::Fit => self.set_viewport(Viewport::fit()),
            Message::ActualPixels => self.set_viewport(self.viewport.actual_pixels()),
            Message::ViewportChanged(viewport) => self.set_viewport(viewport),
            Message::Rendered(request, result) => return self.finish(request, result),
            Message::Keyboard(event) => return self.key(event),
            Message::CopySettings => return Action::CopySettings(self.wanted.frame),
            Message::PasteSettings => return Action::PasteSettings(vec![self.wanted.frame]),
            Message::ResetToAutomatic => {
                return Action::Edit(Command::reset([self.wanted.frame]));
            }
            Message::ApplyToRoll => return Action::ApplyToRoll(self.wanted.frame),
            Message::Crop(CropEvent::Changed(crop)) => {
                return Action::Drag(self.crop_command(crop));
            }
            Message::Crop(CropEvent::Released) => return Action::DragEnd,
            Message::AspectLockToggled(locked) => {
                self.lock_aspect = locked;
                self.overlay
                    .set_aspect(format_aspect_ratio(self.roll.format), locked);
                Task::none()
            }
            Message::RotationInput(value) => {
                self.rotation = value;
                Task::none()
            }
            Message::RotationSubmitted => {
                return self.set_rotation(self.rotation.trim().parse().ok());
            }
            Message::RotationStep(step) => {
                let angle = self.current_crop().map(|crop| {
                    // Snap to the step, so the field shows round values.
                    ((crop.angle_degrees + step) / ROTATION_STEP).round() * ROTATION_STEP
                });
                return self.set_rotation(angle);
            }
            Message::MarginInput(value) => {
                self.margin = value;
                Task::none()
            }
            Message::MarginSubmitted => {
                let percent: Option<f32> = self.margin.trim().parse().ok();
                return self.set_margin(percent.map(|percent| percent / 100.0));
            }
            Message::MarginStep(step) => {
                let margin = self
                    .margin()
                    .map(|margin| ((margin + step) / MARGIN_STEP).round() * MARGIN_STEP);
                return self.set_margin(margin);
            }
            Message::AcceptDetection => {
                return Action::Edit(Command::accept_detection(self.wanted.frame));
            }
        };
        Action::Run(task)
    }

    pub fn view(&self) -> Element<'_, Message> {
        row![self.image_area(), self.panel()]
            .spacing(8)
            .padding(8)
            .into()
    }

    /// Index of the frame that the view shows or loads.
    pub fn frame(&self) -> usize {
        self.wanted.frame
    }

    /// Turns the "Paste" button on or off.
    pub fn set_can_paste(&mut self, can_paste: bool) {
        self.can_paste = can_paste;
    }

    /// Takes the roll after an edit. If the edit changed the frame on
    /// screen, its image renders again; the old image stays until then.
    pub fn set_roll(&mut self, roll: Roll, affected: &[usize]) -> Task<Message> {
        self.roll = roll;
        if !affected.contains(&self.wanted.frame) {
            return Task::none();
        }
        if let Some(crop) = self.current_crop() {
            self.overlay.set_crop(crop);
        }
        self.sync_fields();
        // The negative does not change with the edits, so a crop drag does
        // not wait for renders.
        if self.wanted.stage == Stage::Before {
            return Task::none();
        }
        self.queued = Some(self.wanted);
        self.start_queued()
    }
}

impl State {
    fn image_area(&self) -> Element<'_, Message> {
        let content: Element<'_, Message> = match &self.shown {
            None if self.running.is_some() => Element::from(space()),
            None => center(text("No image.")).into(),
            Some(shown) => {
                let image = ImageView::new(&shown.handle, shown.size, self.viewport)
                    .view()
                    .map(Message::ViewportChanged);
                if self.shows_crop(shown) {
                    stack![image, self.overlay.view().map(Message::Crop)].into()
                } else {
                    image
                }
            }
        };
        let content = match self.loading_text() {
            Some(loading) => stack![content, loading_badge(loading)].into(),
            None => content,
        };
        container(content)
            .width(Length::Fill)
            .height(Length::Fill)
            .clip(true)
            .into()
    }

    /// What the running render loads, for the user; `None` if nothing loads.
    fn loading_text(&self) -> Option<String> {
        self.running?;
        let number = self.roll.frames.get(self.wanted.frame)?.number;
        Some(match self.wanted {
            Request {
                full_resolution: true,
                ..
            } => "Loading full resolution…".to_owned(),
            Request {
                stage: Stage::Before,
                ..
            } => format!("Loading negative of frame {number}…"),
            Request {
                stage: Stage::After,
                ..
            } => format!("Loading frame {number}…"),
        })
    }

    fn panel(&self) -> Element<'_, Message> {
        let count = self.roll.frames.len();
        let index = self.wanted.frame;
        let title = match self.roll.frames.get(index) {
            Some(frame) => format!("Frame {} ({} of {count})", frame.number, index + 1),
            None => "No frame".to_owned(),
        };
        let before = self.wanted.stage == Stage::Before;
        let zoom = match self.viewport.chosen_scale() {
            Some(scale) => format!("Zoom {:.0}%", scale * 100.0),
            None => "Zoom: fit".to_owned(),
        };
        let panel = column![
            button("Back to roll grid").on_press(Message::BackToGrid),
            text(title),
            row![
                button("Previous").on_press_maybe((index > 0).then_some(Message::Previous)),
                button("Next").on_press_maybe((index + 1 < count).then_some(Message::Next)),
            ]
            .spacing(8),
            toggler(before)
                .label("Before (negative)")
                .on_toggle(Message::BeforeToggled),
            toggler(self.grid)
                .label("Grid")
                .on_toggle_maybe(before.then_some(Message::GridToggled)),
            row![
                button("Fit").on_press(Message::Fit),
                button("100%").on_press(Message::ActualPixels),
            ]
            .spacing(8),
            text(zoom),
            self.edit_buttons(),
            self.crop_controls(),
            self.detection_check(),
        ]
        .spacing(12)
        .width(PANEL_WIDTH);
        scrollable(panel).into()
    }

    /// The crop controls work on the negative of the frame on screen, where
    /// the crop shows.
    fn crop_controls(&self) -> Element<'_, Message> {
        let editable = self.scan_size().is_some();
        let has_margin = editable && self.margin().is_some();
        column![
            toggler(self.lock_aspect)
                .label("Lock aspect ratio")
                .on_toggle_maybe(editable.then_some(Message::AspectLockToggled)),
            number_field(
                "Rotation (°)",
                &self.rotation,
                editable.then_some(Message::RotationInput),
                Message::RotationSubmitted,
                Message::RotationStep(-ROTATION_STEP),
                Message::RotationStep(ROTATION_STEP),
            ),
            number_field(
                "Margin (%)",
                &self.margin,
                has_margin.then_some(Message::MarginInput),
                Message::MarginSubmitted,
                Message::MarginStep(-MARGIN_STEP),
                Message::MarginStep(MARGIN_STEP),
            ),
            text(if editable {
                "Drag the crop. Shift: change the aspect lock. Alt: from the center."
            } else {
                "Turn on \"Before\" to edit the crop."
            })
            .size(12),
        ]
        .spacing(8)
        .into()
    }

    /// The reason of the "Check" badge and the "Accept" button; empty if
    /// the frame has no badge.
    fn detection_check(&self) -> Element<'_, Message> {
        let Some(reason) = self.current_frame().and_then(check_reason) else {
            return space().into();
        };
        column![
            container(text("Check the crop"))
                .padding([2, 6])
                .style(container::warning),
            text(reason).size(12),
            button("Accept").on_press(Message::AcceptDetection),
        ]
        .spacing(8)
        .into()
    }

    fn edit_buttons(&self) -> Element<'_, Message> {
        let has_overrides = self
            .roll
            .frames
            .get(self.wanted.frame)
            .is_some_and(|frame| !frame.overrides.is_empty());
        let changed = |message| has_overrides.then_some(message);
        column![
            row![
                button("Copy settings").on_press(Message::CopySettings),
                button("Paste").on_press_maybe(self.can_paste.then_some(Message::PasteSettings)),
            ]
            .spacing(8),
            button("Reset to automatic").on_press_maybe(changed(Message::ResetToAutomatic)),
            button("Apply to roll").on_press_maybe(changed(Message::ApplyToRoll)),
        ]
        .spacing(8)
        .into()
    }

    /// The crop shows only on the uncropped negative.
    fn shows_crop(&self, shown: &Shown) -> bool {
        shown.request.stage == Stage::Before
    }

    fn current_frame(&self) -> Option<&Frame> {
        self.roll.frames.get(self.wanted.frame)
    }

    /// The crop of the frame on screen. A frame without a crop shows the
    /// full scan as its crop, so the user can make one.
    fn current_crop(&self) -> Option<Crop> {
        let crop = effective_params(&self.roll, self.current_frame()?).crop;
        let (rect, angle_degrees) = crop.unwrap_or((
            NormRect {
                x: 0.0,
                y: 0.0,
                width: 1.0,
                height: 1.0,
            },
            0.0,
        ));
        Some(Crop {
            rect: Rectangle::new(
                Point::new(rect.x, rect.y),
                Size::new(rect.width, rect.height),
            ),
            angle_degrees,
        })
    }

    /// Size in pixels of the full scan on screen; `None` if the negative of
    /// the frame does not show. The crop edits need it.
    fn scan_size(&self) -> Option<Size> {
        self.shown
            .as_ref()
            .filter(|shown| shown.request.stage == Stage::Before)
            .filter(|shown| shown.request.frame == self.wanted.frame)
            .map(|shown| shown.size)
    }

    /// Size of the detected image area: the detected crop without the inner
    /// margin of the roll. `None` without a detection.
    fn detected_area(&self) -> Option<Size> {
        let detected = self.current_frame()?.geometry.as_ref()?.crop;
        let kept = 1.0 - 2.0 * self.roll.detect_params.inner_margin;
        Some(Size::new(detected.width / kept, detected.height / kept))
    }

    /// The margin of the crop: the share of the detected image area width
    /// that the crop cuts on each side.
    fn margin(&self) -> Option<f32> {
        let area = self.detected_area()?;
        let crop = self.current_crop()?;
        Some((1.0 - crop.rect.width / area.width) / 2.0)
    }

    /// The edit that sets the crop and the rotation of the frame on screen.
    fn crop_command(&self, crop: Crop) -> Command {
        let mut overrides = self
            .current_frame()
            .map(|frame| frame.overrides.clone())
            .unwrap_or_default();
        overrides.crop = Some(NormRect {
            x: crop.rect.x,
            y: crop.rect.y,
            width: crop.rect.width,
            height: crop.rect.height,
        });
        overrides.rotation = Some(crop.angle_degrees);
        Command::set_overrides([self.wanted.frame], &overrides)
    }

    /// Turns the crop to `degrees`. Without a value, the field shows the
    /// current rotation again.
    fn set_rotation(&mut self, degrees: Option<f32>) -> Action<Message> {
        let (Some(degrees), Some(crop), Some(size)) =
            (degrees, self.current_crop(), self.scan_size())
        else {
            self.sync_fields();
            return Action::None;
        };
        Action::Edit(self.crop_command(rotate_inside(crop, degrees, size)))
    }

    /// Sets the crop to the detected image area less `margin` on each side.
    /// The center and the rotation of the crop stay. Without a value, the
    /// field shows the current margin again.
    fn set_margin(&mut self, margin: Option<f32>) -> Action<Message> {
        let (Some(margin), Some(area), Some(crop), Some(size)) = (
            margin.filter(|margin| margin.is_finite()),
            self.detected_area(),
            self.current_crop(),
            self.scan_size(),
        ) else {
            self.sync_fields();
            return Action::None;
        };
        let kept = 1.0 - 2.0 * margin.clamp(0.0, MAX_MARGIN);
        let extent = Size::new(area.width * kept, area.height * kept);
        let center = crop.rect.center();
        let rect = Rectangle::new(
            Point::new(
                center.x - extent.width / 2.0,
                center.y - extent.height / 2.0,
            ),
            extent,
        );
        let crop = rotate_inside(Crop { rect, ..crop }, crop.angle_degrees, size);
        Action::Edit(self.crop_command(crop))
    }

    /// Shows the rotation and the margin of the frame on screen in the fields.
    fn sync_fields(&mut self) {
        let crop = self.current_crop();
        self.rotation = crop.map_or_else(String::new, |crop| format!("{:.2}", crop.angle_degrees));
        self.margin = self
            .margin()
            .map_or_else(String::new, |margin| format!("{:.1}", margin * 100.0));
    }

    /// Shows the preview of another frame in the same stage. `None` or an
    /// index past the last frame changes nothing.
    fn go_to_frame(&mut self, frame: Option<usize>) -> Task<Message> {
        match frame.filter(|&frame| frame < self.roll.frames.len()) {
            Some(frame) => self.ask(Request {
                frame,
                full_resolution: false,
                ..self.wanted
            }),
            None => Task::none(),
        }
    }

    /// Keeps the new zoom and pan. From 100% the view asks for the full
    /// resolution, because the preview has fewer pixels than the screen.
    fn set_viewport(&mut self, viewport: Viewport) -> Task<Message> {
        self.viewport = viewport;
        if let Some(shown) = &self.shown {
            self.overlay.set_viewport(viewport, shown.size);
        }
        // shortcut: renders the full frame, not only the visible part; render tiles if the full render is too slow.
        let actual_size = viewport.chosen_scale().is_some_and(|scale| scale >= 1.0);
        if actual_size && !self.wanted.full_resolution {
            return self.ask(Request {
                full_resolution: true,
                ..self.wanted
            });
        }
        Task::none()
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
        render(self.engine.clone(), self.roll.clone(), request)
    }

    /// Shows a finished render, unless the user asked for another image
    /// while it ran. Then starts the waiting request.
    fn finish(&mut self, request: Request, result: Result<Shown, String>) -> Action<Message> {
        if self.running == Some(request) {
            self.running = None;
        }
        let stale = request != self.wanted;
        let task = self.start_queued();
        match result {
            _ if stale => Action::Run(task),
            Ok(shown) => {
                self.show(shown);
                Action::Run(task)
            }
            Err(error) => Action::Error(error),
        }
    }

    /// Puts `shown` on screen. A new frame or stage starts at the fit zoom;
    /// a full-resolution render of the same image keeps the zoom and pan.
    fn show(&mut self, shown: Shown) {
        let same_image = self.shown.as_ref().is_some_and(|old| {
            old.request.frame == shown.request.frame && old.request.stage == shown.request.stage
        });
        if !same_image {
            self.viewport = Viewport::fit();
        }
        self.overlay.set_viewport(self.viewport, shown.size);
        self.shown = Some(shown);
        if let Some(crop) = self.current_crop() {
            self.overlay.set_crop(crop);
        }
        self.sync_fields();
    }

    fn key(&mut self, event: keyboard::Event) -> Action<Message> {
        let keyboard::Event::KeyPressed {
            key: Key::Named(named),
            ..
        } = event
        else {
            return Action::None;
        };
        match named {
            Named::ArrowLeft => self.update(Message::Previous),
            Named::ArrowRight => self.update(Message::Next),
            Named::Escape => self.update(Message::BackToGrid),
            _ => Action::None,
        }
    }
}

/// Renders the image of `request` on its own thread, because the CPU work
/// must not block the async executor of the window.
fn render(engine: Engine, roll: Roll, request: Request) -> Task<Message> {
    Task::perform(
        async move {
            let (sender, receiver) = oneshot::channel();
            thread::spawn(move || _ = sender.send(render_image(&engine, &roll, request)));
            receiver
                .await
                .unwrap_or_else(|_| Err("the render stopped unexpectedly".to_owned()))
        },
        move |result| Message::Rendered(request, result),
    )
}

fn render_image(engine: &Engine, roll: &Roll, request: Request) -> Result<Shown, String> {
    let size = if request.full_resolution {
        RenderSize::Full
    } else {
        RenderSize::LongSide(PREVIEW_LONG_SIDE)
    };
    tracing::info!(?request, "rendering frame");
    let (rendered, rgba) = match request.stage {
        Stage::Before => {
            let rendered = engine
                .render_negative(roll, request.frame, size)
                .map_err(error_text)?;
            let rgba = to_rgba_preview(&rendered.image);
            (rendered, rgba)
        }
        Stage::After => {
            let rendered = engine
                .render(roll, request.frame, size)
                .map_err(error_text)?;
            let rgba = encoded_to_rgba(&rendered.image);
            (rendered, rgba)
        }
    };
    Ok(Shown {
        request,
        handle: image::Handle::from_rgba(rgba.width, rgba.height, rgba.pixels),
        size: Size::new(rendered.full_width as f32, rendered.full_height as f32),
    })
}

/// A number field with a "−" and a "+" button. Without `on_input`, all its
/// parts are off.
fn number_field<'a>(
    label: &'a str,
    value: &'a str,
    on_input: Option<fn(String) -> Message>,
    on_submit: Message,
    minus: Message,
    plus: Message,
) -> Element<'a, Message> {
    let enabled = on_input.is_some();
    let on = |message: Message| enabled.then_some(message);
    column![
        text(label),
        row![
            button("−").on_press_maybe(on(minus)),
            text_input("", value)
                .on_input_maybe(on_input)
                .on_submit_maybe(on(on_submit))
                .width(Length::Fill),
            button("+").on_press_maybe(on(plus)),
        ]
        .spacing(4),
    ]
    .spacing(4)
    .into()
}

/// A dimmed layer with `label` in the middle, over the image that loads.
fn loading_badge<'a>(label: String) -> Element<'a, Message> {
    let badge = container(text(label).size(20))
        .padding([12, 20])
        .style(|theme: &Theme| container::Style {
            background: Some(theme.palette().background.into()),
            border: border::rounded(8),
            ..container::Style::default()
        });
    center(badge)
        .style(|_| container::Style::default().background(Color::BLACK.scale_alpha(0.4)))
        .into()
}

#[cfg(test)]
mod tests {
    use inverso_core::NormRect;
    use inverso_project::{FilmFormat, FilmType, Frame};

    use super::*;

    fn roll(frames: u32) -> Roll {
        let frames = (1..=frames)
            .map(|number| Frame::new(number, format!("/roll/{number:02}.tif")))
            .collect();
        let mut roll = Roll::new(FilmType::C41, FilmFormat::Mm35, frames);
        roll.crop = Some(NormRect {
            x: 0.1,
            y: 0.1,
            width: 0.8,
            height: 0.8,
        });
        roll
    }

    fn request(frame: usize, stage: Stage, full_resolution: bool) -> Request {
        Request {
            frame,
            stage,
            full_resolution,
        }
    }

    fn rendered(request: Request) -> Message {
        let shown = Shown {
            request,
            handle: image::Handle::from_rgba(1, 1, vec![0; 4]),
            size: Size::new(3000.0, 2000.0),
        };
        Message::Rendered(request, Ok(shown))
    }

    #[test]
    fn previous_and_next_stay_in_the_roll() {
        let (mut state, _) = State::open(roll(2), 0);
        let _ = state.update(Message::Previous);
        assert_eq!(state.frame(), 0);
        let _ = state.update(Message::Next);
        let _ = state.update(Message::Next);
        assert_eq!(state.frame(), 1);
        assert_eq!(state.wanted, request(1, Stage::After, false));
    }

    #[test]
    fn only_one_render_runs_and_stale_results_are_dropped() {
        let (mut state, _) = State::open(roll(3), 0);
        let first = request(0, Stage::After, false);
        assert_eq!(state.running, Some(first));
        let _ = state.update(Message::Next);
        let _ = state.update(Message::Next);
        assert_eq!(state.running, Some(first));
        assert_eq!(state.queued, Some(request(2, Stage::After, false)));

        let action = state.update(Message::Rendered(first, Err("failed".to_owned())));

        assert!(
            matches!(action, Action::Run(_)),
            "a stale error is not shown"
        );
        assert!(state.shown.is_none());
        assert_eq!(state.running, Some(request(2, Stage::After, false)));
        assert_eq!(state.queued, None);
    }

    #[test]
    fn render_error_of_the_wanted_image_is_shown() {
        let (mut state, _) = State::open(roll(1), 0);
        let action = state.update(Message::Rendered(
            request(0, Stage::After, false),
            Err("cannot decode".to_owned()),
        ));
        assert!(matches!(action, Action::Error(error) if error == "cannot decode"));
        assert_eq!(state.running, None);
    }

    #[test]
    fn zoom_to_actual_pixels_asks_for_full_resolution() {
        let (mut state, _) = State::open(roll(1), 0);
        let _ = state.update(rendered(request(0, Stage::After, false)));
        assert_eq!(state.running, None);

        let _ = state.update(Message::ActualPixels);

        let full = request(0, Stage::After, true);
        assert_eq!(state.running, Some(full));
        let _ = state.update(rendered(full));
        assert_eq!(state.viewport.chosen_scale(), Some(1.0), "the zoom stays");
    }

    #[test]
    fn a_new_frame_or_stage_starts_at_fit() {
        let (mut state, _) = State::open(roll(2), 0);
        let _ = state.update(rendered(request(0, Stage::After, false)));
        let _ = state.update(Message::ActualPixels);
        let _ = state.update(Message::BeforeToggled(true));
        let _ = state.update(rendered(request(0, Stage::After, true)));
        let before = request(0, Stage::Before, false);
        assert_eq!(state.running, Some(before));

        let _ = state.update(rendered(before));

        assert_eq!(state.viewport, Viewport::fit());
        let shown = state.shown.as_ref().unwrap();
        assert_eq!(shown.request, before);
        assert!(state.shows_crop(shown), "the negative shows the crop");
    }

    #[test]
    fn arrow_keys_change_the_frame() {
        let (mut state, _) = State::open(roll(2), 0);
        let key = |named| {
            Message::Keyboard(keyboard::Event::KeyPressed {
                key: Key::Named(named),
                modified_key: Key::Named(named),
                physical_key: keyboard::key::Physical::Unidentified(
                    keyboard::key::NativeCode::Unidentified,
                ),
                location: keyboard::Location::Standard,
                modifiers: keyboard::Modifiers::empty(),
                text: None,
                repeat: false,
            })
        };
        let _ = state.update(key(Named::ArrowRight));
        assert_eq!(state.frame(), 1);
        let _ = state.update(key(Named::ArrowLeft));
        assert_eq!(state.frame(), 0);
        assert!(matches!(
            state.update(key(Named::Escape)),
            Action::Navigate(Destination::RollGrid)
        ));
    }
}
