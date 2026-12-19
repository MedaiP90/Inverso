//! Single-frame view: one frame of the analyzed roll, large, with zoom and
//! pan. "After" shows the positive. "Before" shows the negative after the
//! flat field, not cropped, with the crop overlay: there the user edits the
//! crop and the rotation, and picks the film base with the eyedropper. The
//! full scan shows what the crop can include. The density histogram of the
//! positive has markers for the channel end points. The tone curve editor
//! shows the final curve of the frame with its filmic sliders. On the
//! positive, the dust mask overlay shows the dust spots, and a tool marks
//! spots or strokes to repair or to keep.

use std::collections::HashMap;
use std::thread;

use iced::futures::channel::{mpsc, oneshot};
use iced::keyboard::{self, Key, key::Named};
use iced::widget::{
    button, center, column, container, image, row, scrollable, slider, space, stack, text,
    text_input, toggler,
};
use iced::{Color, ContentFit, Element, Length, Point, Rectangle, Size, Task, Theme, border};
use inverso_core::{
    CHANNELS, ClassSettings, Corrections, DefectSettings, DensityHistogram, DensityRange,
    EXPOSURE_RANGE, EndPoints, FilmBase, FilmicCurve, PerChannel, Sensitivity, ToneCurve,
};
use inverso_engine::{
    Backend, DefectClass, DefectFlag, DustSpots, Engine, GpuNotice, Progress, RenderSize, Step,
    effective_params, format_aspect_ratio, frame_curve, frame_end_points,
};
use inverso_project::{AreaKind, Frame, FrameOverrides, NormRect, Roll};

use super::roll_grid::check_reason;
use super::{Action, Destination, error_text};
use crate::edit::{Command, Turn};
use crate::preview::{encoded_to_rgba, orient_handle, to_display_rgb, to_rgba_preview};
use crate::theme::{
    self, Icon, MONO, MUTED, icon, icon_button, menu_item, readout, section_label, tool_button,
    wide_icon_button,
};
use crate::widgets::curve_editor::{CurveEvent, luminance_bins};
use crate::widgets::histogram::{Axis, HistogramEvent, Marker, Markers, Scale};
use crate::widgets::{
    AreaOutline, Crop, CropEvent, CropOverlay, CurveEditor, DiscTool, DustEvent, DustOverlay,
    Failure, GpuPicture, GpuView, GpuViewEvent, Histogram, ImageView, Mark, MarkKind,
    SampleOverlay, Tool, Viewport, XyPad, XyPadEvent, on_double_click, rotate_inside,
    sprocket_band,
};

/// Long side of the preview render in pixels: sharp on a large screen and
/// fast enough to render while the user waits.
const PREVIEW_LONG_SIDE: usize = 1600;
/// Width of the side panel in logical pixels.
const PANEL_WIDTH: f32 = 340.0;
/// Width of the Negative / Print segmented control.
const STAGE_WIDTH: f32 = 200.0;
/// Size of a frame in the film-strip navigator.
const NAVIGATOR_FRAME: Size = Size::new(72.0, 48.0);
const NAVIGATOR_SPACING: f32 = 6.0;
/// Height of the sprocket bands of the navigator.
const NAVIGATOR_SPROCKETS: f32 = 12.0;
/// Step of the "−" and "+" buttons of the rotation, in degrees.
const ROTATION_STEP: f32 = 0.05;
/// Step of the "−" and "+" buttons of the margin, as a share of the size.
const MARGIN_STEP: f32 = 0.001;
/// Largest margin on each side, as in the roll settings.
const MAX_MARGIN: f32 = 0.2;
/// Size of the film base swatch.
const SWATCH: Size = Size::new(56.0, 40.0);
/// Number of bars of each channel of the density histogram.
const HISTOGRAM_BINS: usize = 128;
const HISTOGRAM_HEIGHT: f32 = 150.0;
/// Share of the pixels in each tail of a channel that the histogram axis
/// can leave out, so a few extreme pixels do not squeeze the bars.
const HISTOGRAM_TAIL: f64 = 0.0005;
/// Free space at each end of the histogram axis, as a share of its span.
const HISTOGRAM_PADDING: f32 = 0.05;
/// Smallest density span of the histogram axis.
const MIN_HISTOGRAM_SPAN: f32 = 0.1;
/// Height of the tone curve graph: about square in the panel.
const CURVE_HEIGHT: f32 = 280.0;
/// Step of the filmic sliders.
const FILMIC_STEP: f32 = 0.01;
/// Step of the exposure slider in EV.
const EXPOSURE_STEP: f32 = 0.05;
/// Height of the white balance pad.
const WHITE_BALANCE_HEIGHT: f32 = 120.0;
/// The white balance values show from -100 to 100.
const WHITE_BALANCE_SCALE: f32 = 100.0;
/// Brush radius in pixels of the full-resolution frame: the size of a
/// common dust speck on a 24 MP scan.
const DEFAULT_BRUSH_RADIUS: f32 = 10.0;
const BRUSH_RADIUS_RANGE: (f32, f32) = (2.0, 200.0);
/// Factor of one brush size step (`[` and `]`).
const BRUSH_STEP: f32 = 1.25;
/// Step of the brush size slider, on the natural log of the radius. The
/// slider is logarithmic, so small brushes get as much travel as large ones.
const BRUSH_LOG_STEP: f32 = 0.01;

/// The processing stage that the view shows.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Stage {
    /// The negative after the flat field, full scan.
    Before,
    /// The converted and cropped positive.
    After,
}

/// The dust tool: what it does to the spots under it, or the kind of
/// detection area that it draws.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Brush {
    /// Marks a spot that the app must repair.
    Add,
    /// Marks a detected spot as image detail, and removes the spots that
    /// the user added there.
    Remove,
    /// Draws an area where the automatic detection works.
    Include,
    /// Draws an area where the automatic detection does not work.
    Exclude,
}

impl Brush {
    /// The kind of area that the tool draws; `None` for a round brush.
    fn area_kind(self) -> Option<AreaKind> {
        match self {
            Self::Include => Some(AreaKind::Include),
            Self::Exclude => Some(AreaKind::Exclude),
            Self::Add | Self::Remove => None,
        }
    }
}

/// The pixels of a shown image.
#[derive(Clone, Debug)]
enum Picture {
    /// An image in memory, for the `image` path.
    Image(image::Handle),
    /// A frame that the window GPU converts and draws.
    Gpu(GpuPicture),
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
    picture: Picture,
    /// Size of the image at full resolution, in scan pixels.
    size: Size,
    /// Density histogram of the positive; `None` for the negative.
    histogram: Option<Box<DensityHistogram>>,
    /// Luminance histogram of the positive; `None` for the negative.
    luminance: Option<Vec<u32>>,
    /// Dust spots of the positive; `None` for the negative.
    dust: Option<DustSpots>,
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
    /// The running render waits for the defect detection.
    detecting: bool,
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
    /// Thumbnails of the roll for the film-strip navigator, by frame index.
    thumbnails: HashMap<usize, image::Handle>,
    /// The settings menu of the top bar is open.
    menu_open: bool,
    /// The eyedropper is on: a drag on the negative picks the film base.
    eyedropper: bool,
    eyedropper_overlay: SampleOverlay,
    /// A film base measurement runs.
    sampling: bool,
    /// The last density histogram and the index of its frame.
    density: Option<(usize, Box<DensityHistogram>)>,
    histogram: Histogram<HISTOGRAM_BINS>,
    /// Map between the marker positions and the densities. It does not
    /// change during a marker drag, so the marker stays under the pointer.
    axis: Option<Axis>,
    /// The frame of `axis`. On the same frame the axis only grows, so a
    /// film base change moves the bars instead of the axis.
    axis_frame: Option<usize>,
    dragging_marker: bool,
    log_scale: bool,
    /// The tone curve of the frame on screen.
    curve_editor: CurveEditor,
    /// The frames selected in the roll grid; "Apply to selected" gives
    /// them the corrections of the frame on screen.
    selection: Vec<usize>,
    dust_overlay: DustOverlay,
    /// The dust brush that is on, if any.
    brush: Option<Brush>,
    /// Brush radius in pixels of the full-resolution frame.
    brush_radius: f32,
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
    BeforeToggled(bool),
    GridToggled(bool),
    Fit,
    ActualPixels,
    ViewportChanged(Viewport),
    Rendered(Request, Result<Shown, String>),
    /// The GPU failed in a render, and the CPU made the image.
    GpuFailed(String),
    /// The window GPU cannot draw the print: the reason.
    GpuViewFailed(String),
    /// The render of this request waits for the defect detection.
    DetectingDefects(Request),
    Keyboard(keyboard::Event),
    CopySettings,
    PasteSettings,
    ResetToAutomatic,
    /// Changes the orientation of the frame on screen.
    Orient(Turn),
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
    /// Click on a frame of the film-strip navigator.
    GoTo(usize),
    /// Opens or closes the settings menu of the top bar.
    MenuToggled(bool),
    EyedropperToggled(bool),
    /// The user picked this area of the negative with the eyedropper.
    BaseAreaPicked(NormRect),
    /// The measured film base and the frame that gets it.
    BaseSampled(usize, Result<FilmBase, String>),
    /// Gives all frames the film base of the frame on screen.
    ApplyFilmBaseToRoll,
    ResetFilmBase,
    Histogram(HistogramEvent),
    LogScaleToggled(bool),
    /// Gives the end points of the frame on screen to all frames.
    ResetEndPoints,
    Curve(CurveEvent),
    /// A filmic slider moved to this value.
    FilmicChanged(FilmicCurve),
    FilmicReleased,
    /// Gives all frames the tone curve of the frame on screen.
    ApplyCurveToRoll,
    ResetCurve,
    /// The exposure slider moved to this value in EV.
    ExposureChanged(f32),
    /// The user released the exposure slider or the white balance pad.
    CorrectionReleased,
    ResetExposure,
    /// Gives all frames the exposure of the frame on screen.
    ApplyExposureToRoll,
    WhiteBalance(XyPadEvent),
    ResetWhiteBalance,
    /// Gives all frames the white balance of the frame on screen.
    ApplyWhiteBalanceToRoll,
    /// Turns the gray world of the slide frame on screen on or off (reset).
    GrayWorldToggled(bool),
    /// Gives all frames the gray-world setting of the frame on screen.
    ApplyGrayWorldToRoll,
    /// Gives the frames selected in the grid the corrections of the frame
    /// on screen.
    ApplyCorrectionsToSelected,
    /// Shows or hides the mask of the automatic detection or of the user.
    MaskToggled(MarkKind, bool),
    /// Turns a brush on, or off if it is on.
    BrushSelected(Brush),
    /// Multiplies the brush radius by this factor.
    BrushResized(f32),
    /// The new brush radius from the size slider.
    BrushRadiusChanged(f32),
    /// The disc centers of a finished spot or stroke.
    Painted(Vec<Point>),
    /// Two opposite corners of a drawn detection area.
    AreaDrawn(Point, Point),
    /// Removes all detection areas of the frame on screen.
    AreasCleared,
    /// New defect detection settings of the frame on screen; `None` turns
    /// the detection off.
    DefectsChanged(Option<DefectSettings>),
}

impl State {
    /// Runs the next renders on `backend`. The engine keeps its caches.
    pub fn set_backend(&mut self, backend: Backend) {
        self.engine = std::mem::take(&mut self.engine).with_backend(backend);
    }

    /// Takes the window renderer: `true` for `wgpu`. The next renders of
    /// the print use the GPU view if the engine also runs on the GPU.
    pub fn set_wgpu_renderer(&mut self, wgpu: bool) {
        self.wgpu_renderer = wgpu;
    }

    /// The image of `request` converts and shows on the window GPU: it is
    /// the print, the engine runs on the GPU, the window renderer is `wgpu`,
    /// and the GPU view did not fail. Else the engine converts it and the
    /// `image` widget shows it.
    fn uses_gpu_view(&self, request: Request) -> bool {
        request.stage == Stage::After
            && self.engine.backend().gpu().is_some()
            && self.wgpu_renderer
            && self.gpu_view_failure.get().is_none()
    }

    /// Makes the screen for the frame at `frame` of the analyzed `roll` and
    /// starts the render of its preview. The film-strip navigator shows the
    /// `thumbnails` of the roll.
    pub fn open(
        roll: Roll,
        frame: usize,
        thumbnails: HashMap<usize, image::Handle>,
        engine: Engine,
        wgpu_renderer: bool,
    ) -> (Self, Task<Message>) {
        let mut overlay = CropOverlay::default();
        overlay.set_aspect(format_aspect_ratio(roll.format), true);
        let wanted = Request {
            frame,
            stage: Stage::After,
            full_resolution: false,
        };
        let mut state = Self {
            roll,
            engine,
            wanted,
            queued: None,
            running: None,
            shown: None,
            detecting: false,
            viewport: Viewport::fit(),
            overlay,
            grid: false,
            lock_aspect: true,
            rotation: String::new(),
            margin: String::new(),
            can_paste: false,
            thumbnails,
            menu_open: false,
            eyedropper: false,
            eyedropper_overlay: SampleOverlay::default(),
            sampling: false,
            density: None,
            histogram: Histogram::new([[0; HISTOGRAM_BINS]; CHANNELS]),
            axis: None,
            axis_frame: None,
            dragging_marker: false,
            log_scale: false,
            curve_editor: CurveEditor::default(),
            selection: Vec::new(),
            dust_overlay: DustOverlay::default(),
            brush: None,
            brush_radius: DEFAULT_BRUSH_RADIUS,
            wgpu_renderer,
            gpu_view_failure: Failure::default(),
        };
        let task = state.ask(wanted);
        (state, task)
    }

    pub fn update(&mut self, message: Message) -> Action<Message> {
        if is_menu_command(&message) {
            self.menu_open = false;
        }
        let task = match message {
            Message::BackToGrid => return Action::Navigate(Destination::RollGrid),
            Message::Previous => self.go_to_frame(self.wanted.frame.checked_sub(1)),
            Message::Next => self.go_to_frame(Some(self.wanted.frame + 1)),
            Message::GoTo(frame) => self.go_to_frame(Some(frame)),
            Message::MenuToggled(open) => {
                self.menu_open = open;
                Task::none()
            }
            Message::BeforeToggled(before) => {
                self.eyedropper = false;
                self.set_brush(None);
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
            Message::GpuFailed(text) => return Action::Error(text),
            Message::GpuViewFailed(text) => {
                // The print renders again, on the `image` path.
                self.queued = Some(self.wanted);
                return Action::Run(Task::batch([
                    self.start_queued(),
                    Task::done(Message::GpuFailed(text)),
                ]));
            }
            Message::DetectingDefects(request) => {
                self.detecting = self.running == Some(request);
                Task::none()
            }
            Message::Keyboard(event) => return self.key(event),
            Message::CopySettings => return Action::CopySettings(self.wanted.frame),
            Message::PasteSettings => return Action::PasteSettings(vec![self.wanted.frame]),
            Message::ResetToAutomatic => return Action::ResetFrames(vec![self.wanted.frame]),
            Message::Orient(turn) => return Action::Orient(vec![self.wanted.frame], turn),
            Message::ApplyToRoll => {
                return Action::ApplyToRoll {
                    frame: self.wanted.frame,
                    build: Command::apply_to_roll,
                    question: "The changed values of this frame become the values of the roll. \
                               The same changes on the other frames are removed. Continue?",
                };
            }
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
            Message::EyedropperToggled(on) => {
                self.eyedropper = on && self.can_sample();
                Task::none()
            }
            Message::BaseAreaPicked(rect) => {
                self.eyedropper = false;
                self.sampling = true;
                let target = self.wanted.frame;
                let (engine, roll, frame) =
                    (self.engine.clone(), self.roll.clone(), self.wanted.frame);
                Task::perform(
                    on_thread(move || {
                        engine
                            .sample_film_base(&roll, frame, rect)
                            .map_err(error_text)
                    }),
                    move |result| Message::BaseSampled(target, result),
                )
            }
            Message::BaseSampled(target, result) => {
                self.sampling = false;
                return match result {
                    Ok(base) => {
                        Action::Edit(Command::set_film_base(&self.roll, target, Some(base)))
                    }
                    Err(error) => Action::Error(error),
                };
            }
            Message::ApplyFilmBaseToRoll => {
                return Action::ApplyToRoll {
                    frame: self.wanted.frame,
                    build: Command::apply_film_base_to_roll,
                    question: if self.roll.film.is_slide() {
                        "All frames of the roll get the black point of this frame. Continue?"
                    } else {
                        "All frames of the roll get the film base of this frame. Continue?"
                    },
                };
            }
            Message::ResetFilmBase => {
                return Action::Edit(Command::set_film_base(&self.roll, self.wanted.frame, None));
            }
            Message::Histogram(HistogramEvent::Moved(moved)) => {
                let (Some(axis), Some(mut points)) = (self.axis, self.end_points()) else {
                    return Action::None;
                };
                self.dragging_marker = true;
                let density = axis.value(moved.position);
                let mut ranges = points.channels();
                let range = &mut ranges[moved.channel];
                match moved.marker {
                    Marker::Start => range.start = density,
                    Marker::End => range.end = density,
                }
                points = points.like(ranges);
                let frame = Some(self.wanted.frame);
                return Action::Drag(Command::set_end_points(&self.roll, frame, Some(points)));
            }
            Message::Histogram(HistogramEvent::Released) => {
                self.dragging_marker = false;
                self.refresh_histogram();
                return Action::DragEnd;
            }
            Message::LogScaleToggled(log) => {
                self.log_scale = log;
                self.histogram
                    .set_scale(if log { Scale::Log } else { Scale::Sqrt });
                Task::none()
            }
            Message::ResetEndPoints => {
                return match self.end_points_reset() {
                    Some((target, _)) => {
                        Action::Edit(Command::set_end_points(&self.roll, target, None))
                    }
                    None => Action::None,
                };
            }
            Message::Curve(CurveEvent::Released) | Message::FilmicReleased => {
                return Action::DragEnd;
            }
            Message::Curve(event) => {
                let Some(curve) = self.curve_editor.curve_after(event) else {
                    return Action::None;
                };
                let command = Command::set_curve(&self.roll, Some(self.wanted.frame), Some(curve));
                return match event {
                    CurveEvent::PointRemoved(_) => Action::Edit(command),
                    _ => Action::Drag(command),
                };
            }
            Message::FilmicChanged(filmic) => {
                let curve = ToneCurve {
                    filmic,
                    points: self.curve_editor.curve().points.clone(),
                };
                let frame = Some(self.wanted.frame);
                return Action::Drag(Command::set_curve(&self.roll, frame, Some(curve)));
            }
            Message::ApplyCurveToRoll => {
                return Action::ApplyToRoll {
                    frame: self.wanted.frame,
                    build: Command::apply_curve_to_roll,
                    question: "All frames of the roll get the tone curve of this frame. Continue?",
                };
            }
            Message::ResetCurve => {
                return match self.curve_reset() {
                    Some((target, _)) => Action::Edit(Command::set_curve(&self.roll, target, None)),
                    None => Action::None,
                };
            }
            Message::ExposureChanged(exposure) => {
                let frame = self.wanted.frame;
                return Action::Drag(Command::set_exposure(&self.roll, frame, exposure));
            }
            Message::WhiteBalance(XyPadEvent::Moved(value)) => {
                let frame = self.wanted.frame;
                let command = Command::set_white_balance(&self.roll, frame, value.x, value.y);
                return Action::Drag(command);
            }
            Message::CorrectionReleased | Message::WhiteBalance(XyPadEvent::Released) => {
                return Action::DragEnd;
            }
            Message::ResetExposure => {
                return Action::Edit(Command::set_exposure(&self.roll, self.wanted.frame, 0.0));
            }
            Message::ResetWhiteBalance => {
                let frame = self.wanted.frame;
                return Action::Edit(Command::set_white_balance(&self.roll, frame, 0.0, 0.0));
            }
            Message::ApplyExposureToRoll => {
                return Action::ApplyToRoll {
                    frame: self.wanted.frame,
                    build: Command::apply_exposure_to_roll,
                    question: "All frames of the roll get the exposure of this frame. Continue?",
                };
            }
            Message::ApplyWhiteBalanceToRoll => {
                return Action::ApplyToRoll {
                    frame: self.wanted.frame,
                    build: Command::apply_white_balance_to_roll,
                    question: "All frames of the roll get the white balance of this frame. \
                               Continue?",
                };
            }
            Message::GrayWorldToggled(on) => {
                return Action::Edit(Command::set_gray_world(&self.roll, self.wanted.frame, on));
            }
            Message::ApplyGrayWorldToRoll => {
                return Action::ApplyToRoll {
                    frame: self.wanted.frame,
                    build: Command::apply_gray_world_to_roll,
                    question: "All frames of the roll get the gray-world setting of this frame. \
                               Continue?",
                };
            }
            Message::ApplyCorrectionsToSelected => {
                let selection = self.selection.iter().copied();
                return Command::apply_corrections_to(&self.roll, self.wanted.frame, selection)
                    .map_or(Action::None, Action::Edit);
            }
            Message::MaskToggled(kind, show) => {
                self.dust_overlay.set_show_marks(kind, show);
                Task::none()
            }
            Message::BrushSelected(brush) => {
                self.set_brush((self.brush != Some(brush)).then_some(brush));
                Task::none()
            }
            Message::BrushResized(factor) => {
                self.set_brush_radius(self.brush_radius * factor);
                Task::none()
            }
            Message::BrushRadiusChanged(radius) => {
                self.set_brush_radius(radius);
                Task::none()
            }
            Message::Painted(points) => return self.paint(&points),
            Message::AreaDrawn(from, to) => return self.add_area(from, to),
            Message::AreasCleared => return self.clear_areas(),
            Message::DefectsChanged(defects) => return self.set_defects(defects),
        };
        Action::Run(task)
    }

    pub fn view(&self) -> Element<'_, Message> {
        let body = row![
            column![self.image_area(), self.navigator()],
            container(space())
                .width(1)
                .height(Length::Fill)
                .style(theme::divider),
            self.panel(),
        ];
        let screen = column![self.top_bar(), body];
        if !self.menu_open {
            return screen.into();
        }
        theme::with_menu(screen, self.settings_menu(), Message::MenuToggled(false))
    }

    /// Shows a new thumbnail of the frame at `index` in the navigator.
    pub fn set_thumbnail(&mut self, index: usize, thumbnail: image::Handle) {
        self.thumbnails.insert(index, thumbnail);
    }

    /// Mirrors and turns the print on screen if it shows one of `frames`,
    /// until its new render is ready.
    pub fn turn_preview(&mut self, frames: &[usize], mirror: bool, quarter_turns: u8) {
        let Some(shown) = self.shown.as_mut().filter(|shown| {
            shown.request.stage == Stage::After && frames.contains(&shown.request.frame)
        }) else {
            return;
        };
        shown.picture = match &shown.picture {
            Picture::Image(handle) => Picture::Image(orient_handle(handle, mirror, quarter_turns)),
            Picture::Gpu(picture) => Picture::Gpu(picture.turned(mirror, quarter_turns)),
        };
        if quarter_turns % 2 == 1 {
            shown.size = Size::new(shown.size.height, shown.size.width);
        }
        // The dust marks come back with the new render.
        shown.dust = None;
        self.refresh_dust_marks();
    }

    /// Index of the frame that the view shows or loads.
    pub fn frame(&self) -> usize {
        self.wanted.frame
    }

    /// Keeps the frames selected in the roll grid.
    pub fn set_selection(&mut self, frames: Vec<usize>) {
        self.selection = frames;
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
        self.refresh_histogram();
        self.refresh_curve();
        self.refresh_dust_marks();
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
                let image = match &shown.picture {
                    Picture::Image(handle) => ImageView::new(handle, shown.size, self.viewport)
                        .view()
                        .map(Message::ViewportChanged),
                    Picture::Gpu(picture) => {
                        GpuView::new(picture, shown.size, self.viewport, &self.gpu_view_failure)
                            .view()
                            .map(|event| match event {
                                GpuViewEvent::Viewport(viewport) => {
                                    Message::ViewportChanged(viewport)
                                }
                                GpuViewEvent::Failed(error) => Message::GpuViewFailed(error),
                            })
                    }
                };
                let image: Element<'_, Message> = if self.eyedropper && self.shows_crop(shown) {
                    stack![
                        image,
                        self.eyedropper_overlay.view().map(Message::BaseAreaPicked)
                    ]
                    .into()
                } else if self.shows_crop(shown) {
                    stack![image, self.overlay.view().map(Message::Crop)].into()
                } else if self.shows_dust_overlay(shown) {
                    stack![
                        image,
                        self.dust_overlay.view().map(|event| match event {
                            DustEvent::Painted(points) => Message::Painted(points),
                            DustEvent::AreaDrawn(from, to) => Message::AreaDrawn(from, to),
                            DustEvent::ViewportChanged(viewport) =>
                                Message::ViewportChanged(viewport),
                        })
                    ]
                    .into()
                } else {
                    image
                };
                stack![image, self.zoom_badge()].into()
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
            .style(theme::neutral_surround)
            .into()
    }

    /// The zoom level in a small badge at the bottom left of the image area.
    fn zoom_badge(&self) -> Element<'_, Message> {
        let zoom = match self.viewport.chosen_scale() {
            Some(scale) => format!("{:.0}%", scale * 100.0),
            None => "Fit".to_owned(),
        };
        let badge = container(text(zoom).font(MONO).size(12))
            .padding([2, 6])
            .style(theme::badge);
        container(badge)
            .padding(8)
            .align_left(Length::Fill)
            .align_bottom(Length::Fill)
            .into()
    }

    /// The film strip with the thumbnails of the roll: a click opens a frame.
    // shortcut: the strip does not scroll to the frame on screen; add a
    // scroll operation when long rolls make this a problem.
    fn navigator(&self) -> Element<'_, Message> {
        let frames = self.roll.frames.iter().enumerate().map(|(index, frame)| {
            let picture: Element<'_, Message> = match self.thumbnails.get(&index) {
                Some(handle) => image(handle.clone())
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .content_fit(ContentFit::Cover)
                    .into(),
                None => center(text(frame.number.to_string()).font(MONO).size(11)).into(),
            };
            let style = if index == self.wanted.frame {
                theme::selected_frame
            } else {
                container::transparent
            };
            button(
                container(picture)
                    .padding(2)
                    .width(NAVIGATOR_FRAME.width)
                    .height(NAVIGATOR_FRAME.height)
                    .style(style),
            )
            .padding(0)
            .style(button::text)
            .on_press(Message::GoTo(index))
            .into()
        });
        let count = self.roll.frames.len() as f32;
        let width = count * (NAVIGATOR_FRAME.width + NAVIGATOR_SPACING) + NAVIGATOR_SPACING;
        let strip = container(column![
            sprocket_band(NAVIGATOR_SPROCKETS, theme::SPROCKET_HOLE),
            container(row(frames).spacing(NAVIGATOR_SPACING)).padding([0.0, NAVIGATOR_SPACING]),
            sprocket_band(NAVIGATOR_SPROCKETS, theme::SPROCKET_HOLE),
        ])
        .width(width)
        .style(theme::film_strip);
        container(
            scrollable(strip).direction(scrollable::Direction::Horizontal(
                scrollable::Scrollbar::new().width(6).scroller_width(6),
            )),
        )
        .padding([8, 12])
        .width(Length::Fill)
        .style(theme::chrome)
        .into()
    }

    /// What the running render loads, for the user; `None` if nothing loads.
    fn loading_text(&self) -> Option<String> {
        self.running?;
        if self.detecting {
            return Some("Detecting defects…".to_owned());
        }
        let number = self.roll.frames.get(self.wanted.frame)?.number;
        Some(match self.wanted {
            Request {
                full_resolution: true,
                ..
            } => "Loading full resolution…".to_owned(),
            Request {
                stage: Stage::Before,
                ..
            } if self.roll.film.is_slide() => format!("Loading scan of frame {number}…"),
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

    /// Back to the roll at the left, the frame counter in the center, and
    /// the show mode and the settings menu at the right.
    fn top_bar(&self) -> Element<'_, Message> {
        let count = self.roll.frames.len();
        let index = self.wanted.frame;
        let number = self
            .current_frame()
            .map_or_else(|| "--".to_owned(), |frame| format!("{:02}", frame.number));
        let before = self.wanted.stage == Stage::Before;
        let counter = row![
            button(icon(Icon::ChevronLeft))
                .on_press_maybe((index > 0).then_some(Message::Previous)),
            readout(number, 26.0),
            button(icon(Icon::ChevronRight))
                .on_press_maybe((index + 1 < count).then_some(Message::Next)),
            text(format!("{} of {count}", index + 1))
                .size(12)
                .color(MUTED),
        ]
        .spacing(10)
        .align_y(iced::Center);
        let stage = row![
            theme::segment(
                if self.roll.film.is_slide() {
                    "Scan"
                } else {
                    "Negative"
                },
                before,
                Message::BeforeToggled(true),
            ),
            theme::segment("Print", !before, Message::BeforeToggled(false)),
        ]
        .spacing(4)
        .width(STAGE_WIDTH);
        let menu = theme::menu_button(Message::MenuToggled(!self.menu_open));
        let bar = row![
            container(icon_button(
                Icon::ArrowLeft,
                "Roll",
                Some(Message::BackToGrid)
            ))
            .align_left(Length::Fill),
            counter,
            container(row![stage, menu].spacing(8).align_y(iced::Center)).align_right(Length::Fill),
        ]
        .align_y(iced::Center);
        theme::top_bar(bar)
    }

    /// The settings actions of the frame: copy, paste, reset, and apply to
    /// the roll.
    fn settings_menu(&self) -> Element<'_, Message> {
        let has_overrides = self
            .current_frame()
            .is_some_and(|frame| !frame.overrides.is_empty());
        let changed = |message| has_overrides.then_some(message);
        theme::menu([
            menu_item(Icon::Copy, "Copy settings", Some(Message::CopySettings)),
            menu_item(
                Icon::ClipboardPaste,
                "Paste settings",
                self.can_paste.then_some(Message::PasteSettings),
            ),
            menu_item(
                Icon::RotateCcw,
                "Reset to automatic",
                changed(Message::ResetToAutomatic),
            ),
            menu_item(Icon::Film, "Apply to roll", changed(Message::ApplyToRoll)),
        ])
    }

    /// The editing tools of the frame.
    fn panel(&self) -> Element<'_, Message> {
        let before = self.wanted.stage == Stage::Before;
        let slide = self.roll.film.is_slide();
        let panel = column![
            section_label("View"),
            row![
                wide_icon_button(Icon::Scan, "Fit", Some(Message::Fit)),
                wide_icon_button(Icon::ZoomIn, "100%", Some(Message::ActualPixels)),
            ]
            .spacing(8)
            .align_y(iced::Center),
            toggler(self.grid)
                .label("Grid")
                .on_toggle_maybe(before.then_some(Message::GridToggled)),
            theme::rule(),
            section_label("Orientation"),
            print_only(
                before,
                orientation_controls(),
                "The orientation shows only on the print.",
            ),
            theme::rule(),
            section_label("Crop"),
            negative_only(
                before,
                column![self.crop_controls(), self.detection_check()].spacing(14),
                if slide {
                    "The crop shows only on the scan."
                } else {
                    "The crop shows only on the negative."
                },
            ),
            theme::rule(),
            section_label(if slide { "Black point" } else { "Film base" }),
            negative_only(
                before,
                self.film_base_controls(),
                if slide {
                    "The black point is picked on the scan."
                } else {
                    "The film base is picked on the negative."
                },
            ),
            theme::rule(),
            section_label(if slide {
                "Black and white points"
            } else {
                "End points"
            }),
            self.end_point_controls(),
            theme::rule(),
            section_label("Corrections"),
            self.correction_controls(),
            theme::rule(),
            section_label("Tone curve"),
            self.curve_controls(),
            theme::rule(),
            section_label("Automatic defect detection"),
            print_only(
                before,
                self.automatic_controls(),
                "The defect mask shows only on the print.",
            ),
            theme::rule(),
            section_label("Manual defect detection"),
            print_only(
                before,
                self.manual_controls(),
                "The defect mask shows only on the print.",
            ),
        ]
        .spacing(14)
        .padding(16)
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
            text("Drag the crop. Shift: change the aspect lock. Alt: from the center.").size(12),
        ]
        .spacing(8)
        .into()
    }

    /// The film base swatch and values, the eyedropper, and the reset. The
    /// eyedropper works on the negative of the frame on screen.
    fn film_base_controls(&self) -> Element<'_, Message> {
        let Some(automatic) = self.roll.negative.map(|params| params.film_base) else {
            return text("The roll is not analyzed.").size(12).into();
        };
        let frame_base = self
            .current_frame()
            .and_then(|frame| frame.overrides.film_base);
        let (base, source) = match frame_base {
            Some(base) => (base, "Manual"),
            None => (automatic, "Automatic"),
        };
        // A gray base gives three equal channels: a gray swatch.
        let [red, green, blue] = to_display_rgb(base.channels());
        let swatch = container(space())
            .width(SWATCH.width)
            .height(SWATCH.height)
            .style(theme::swatch(Color::from_rgb8(red, green, blue)));
        let base_text = match base.values() {
            PerChannel::Rgb([r, g, b]) => format!("R {r:.3}  G {g:.3}  B {b:.3}"),
            PerChannel::Gray(gray) => format!("Gray {gray:.3}"),
        };
        let values = column![
            text(base_text).font(MONO).size(12),
            text(source).size(12).color(MUTED),
        ]
        .spacing(4);
        let roll_differs = self
            .roll
            .frames
            .iter()
            .any(|frame| frame.overrides.film_base != frame_base);
        // A slide has no film base: the same value is its black point.
        let slide = self.roll.film.is_slide();
        let hint = match (self.sampling, self.eyedropper, slide) {
            (true, _, false) => "Measuring the film base…",
            (true, _, true) => "Measuring the black point…",
            (false, true, false) => {
                "Drag a rectangle on clear film base, for example between the frames."
            }
            (false, true, true) => "Drag a rectangle on the dark border, outside the image.",
            (false, false, false) => "Pick a new film base on the negative.",
            (false, false, true) => "Pick a new black point on the scan.",
        };
        let buttons = row![
            // While the eyedropper is on, the button stops it.
            if self.eyedropper {
                tool_button(
                    Icon::X,
                    "Stop picking",
                    Some(Message::EyedropperToggled(false)),
                )
            } else {
                tool_button(
                    Icon::Pipette,
                    if slide {
                        "Pick the black point on the scan"
                    } else {
                        "Pick the film base on the negative"
                    },
                    self.can_sample()
                        .then_some(Message::EyedropperToggled(true)),
                )
            },
            tool_button(
                Icon::Film,
                if slide {
                    "Apply to roll: all frames get this black point"
                } else {
                    "Apply to roll: all frames get this film base"
                },
                roll_differs.then_some(Message::ApplyFilmBaseToRoll),
            ),
            tool_button(
                Icon::RotateCcw,
                "Reset to automatic",
                frame_base.is_some().then_some(Message::ResetFilmBase),
            ),
        ]
        .spacing(8);
        let mut controls = column![
            row![swatch, values].spacing(12).align_y(iced::Center),
            buttons,
            text(hint).size(12),
        ]
        .spacing(8);
        if frame_base.is_some() && base.is_far_from(&automatic) {
            controls = controls.push(
                container(
                    text(if slide {
                        "Far from the automatic black point. Make sure that the area has only the \
                         dark border."
                    } else {
                        "Far from the automatic film base. Make sure that the area has only film \
                         base."
                    })
                    .size(12),
                )
                .padding([4, 6])
                .style(container::warning),
            );
        }
        controls.into()
    }

    /// The eyedropper needs the negative of the frame on screen and the
    /// reference exposure of an analyzed roll.
    fn can_sample(&self) -> bool {
        !self.sampling && self.roll.negative.is_some() && self.scan_size().is_some()
    }

    /// The density histogram of the frame on screen with the end point
    /// markers, the scale and scope switches, and the reset.
    fn end_point_controls(&self) -> Element<'_, Message> {
        let Some(points) = self.end_points() else {
            return text("The roll is not analyzed.").size(12).into();
        };
        let overrides = self.current_frame().map(|frame| &frame.overrides);
        let frame_points = overrides.and_then(|overrides| overrides.end_points);
        let has_base = overrides.is_some_and(|overrides| overrides.film_base.is_some());
        let measured = self
            .current_frame()
            .is_some_and(|frame| frame.auto_end_points.is_some());
        let slide = self.roll.film.is_slide();
        let source = match (frame_points, self.roll.end_points) {
            (Some(_), _) => "Manual, this frame",
            (None, _) if has_base && slide => "Automatic, from the black point",
            (None, _) if has_base => "Automatic, from the film base",
            (None, Some(_)) => "Manual, roll",
            (None, None) if measured => "Automatic, this frame",
            (None, None) => "Automatic, roll (analyze again for this frame)",
        };
        let reset = self.end_points_reset();
        let histogram: Element<'_, Message> = if self.shows_histogram() {
            self.histogram.view().map(Message::Histogram)
        } else {
            center(
                text("Turn on \"Print\" to see the histogram.")
                    .size(12)
                    .color(MUTED),
            )
            .into()
        };
        let names: &[&str] = if points.is_gray() {
            &["Gray"]
        } else {
            &["R", "G", "B"]
        };
        let values = points
            .channels()
            .iter()
            .zip(names)
            .map(|(range, name)| {
                if slide {
                    // The slide points are log10 values; the linear values are easier to read.
                    let (black, white) = (10f32.powf(range.start), 10f32.powf(range.end));
                    format!("{name} {black:.3}–{white:.2}")
                } else {
                    format!("{name} {:.2}–{:.2}", range.start, range.end)
                }
            })
            .collect::<Vec<_>>()
            .join("  ");
        column![
            container(histogram)
                .width(Length::Fill)
                .height(HISTOGRAM_HEIGHT),
            column![
                text(values).font(MONO).size(12),
                text(source).size(12).color(MUTED),
            ]
            .spacing(4),
            toggler(self.log_scale)
                .label("Log scale")
                .on_toggle(Message::LogScaleToggled),
            tool_button(
                Icon::RotateCcw,
                reset.map_or("Reset end points", |(_, tip)| tip),
                reset.map(|_| Message::ResetEndPoints),
            ),
            text(if slide {
                "Drag a marker to move the black or the white point of a channel of this frame."
            } else {
                "Drag a marker to move the start or the end of a channel of this frame."
            })
            .size(12),
        ]
        .spacing(8)
        .into()
    }

    /// The histogram shows only for the frame it was made from.
    fn shows_histogram(&self) -> bool {
        self.axis.is_some()
            && self
                .density
                .as_ref()
                .is_some_and(|(frame, _)| *frame == self.wanted.frame)
    }

    /// The end points that the frame on screen uses: its own, else the
    /// roll ones, else the automatic ones.
    fn end_points(&self) -> Option<EndPoints> {
        let params = self.roll.negative?;
        Some(frame_end_points(&self.roll, self.current_frame()?, &params))
    }

    /// What "Reset end points" changes, with its tooltip: the end points of
    /// the frame on screen if it has its own (back to the roll ones), else
    /// the manual roll end points (`None`: back to the automatic ones).
    /// `None` if nothing is manual.
    fn end_points_reset(&self) -> Option<(Option<usize>, &'static str)> {
        let frame = self.current_frame()?;
        if frame.overrides.end_points.is_some() {
            Some((
                Some(self.wanted.frame),
                "Reset to the end points of the roll",
            ))
        } else if self.roll.end_points.is_some() {
            Some((None, "Reset the roll to the automatic end points"))
        } else {
            None
        }
    }

    /// Shows the histogram of the frame on screen and its end points. The
    /// axis and the bars stay as they are during a marker drag.
    fn refresh_histogram(&mut self) {
        let Some(points) = self.end_points() else {
            return;
        };
        let density = self
            .density
            .as_ref()
            .filter(|(frame, _)| *frame == self.wanted.frame);
        if let Some((frame, histogram)) = density.filter(|_| !self.dragging_marker) {
            let mut axis = density_axis(histogram, &points.channels());
            if let Some(old) = self.axis.filter(|_| self.axis_frame == Some(*frame)) {
                axis = Axis {
                    min: axis.min.min(old.min),
                    max: axis.max.max(old.max),
                };
            }
            self.histogram.set_bins(display_bins(histogram, axis));
            self.axis = Some(axis);
            self.axis_frame = Some(*frame);
        }
        self.histogram.set_gray(points.is_gray());
        if let Some(axis) = self.axis {
            self.histogram
                .set_markers(points.channels().map(|range| Markers {
                    start: axis.position(range.start),
                    end: axis.position(range.end),
                }));
        }
    }

    /// The exposure slider and the white balance pad of the frame on screen,
    /// each with its "Apply to roll" and reset buttons, and "Apply to
    /// selected" when more than one frame is selected in the roll grid.
    fn correction_controls(&self) -> Element<'_, Message> {
        let corrections = self.corrections();
        let has_exposure = corrections.exposure != 0.0;
        let has_white_balance = corrections.temperature != 0.0 || corrections.tint != 0.0;
        let exposure = column![
            value_row("Exposure (EV)", format!("{:+.2}", corrections.exposure)),
            on_double_click(
                slider(
                    EXPOSURE_RANGE.0..=EXPOSURE_RANGE.1,
                    corrections.exposure,
                    Message::ExposureChanged
                )
                .step(EXPOSURE_STEP)
                .on_release(Message::CorrectionReleased),
                Message::ResetExposure,
            ),
            row![
                tool_button(
                    Icon::Film,
                    "Apply to roll: all frames get this exposure",
                    Some(Message::ApplyExposureToRoll),
                ),
                tool_button(
                    Icon::RotateCcw,
                    "Reset exposure to 0",
                    has_exposure.then_some(Message::ResetExposure),
                ),
            ]
            .spacing(8),
        ]
        .spacing(4);
        let white_balance = column![
            value_row(
                "White balance",
                format!(
                    "T {:+.0}  M {:+.0}",
                    corrections.temperature * WHITE_BALANCE_SCALE,
                    corrections.tint * WHITE_BALANCE_SCALE
                ),
            ),
            container(on_double_click(
                XyPad::new(corrections.temperature, corrections.tint)
                    .view()
                    .map(Message::WhiteBalance),
                Message::ResetWhiteBalance,
            ))
            .width(Length::Fill)
            .height(WHITE_BALANCE_HEIGHT)
            .style(theme::neutral_surround),
            row![
                tool_button(
                    Icon::Film,
                    "Apply to roll: all frames get this white balance",
                    Some(Message::ApplyWhiteBalanceToRoll),
                ),
                tool_button(
                    Icon::RotateCcw,
                    "Reset white balance to 0",
                    has_white_balance.then_some(Message::ResetWhiteBalance),
                ),
            ]
            .spacing(8),
        ]
        .spacing(4);
        let gray_world = self
            .current_frame()
            .is_some_and(|frame| effective_params(&self.roll, frame).gray_world);
        let gray_world = column![
            value_row(
                "Gray world",
                if gray_world { "On" } else { "Off" }.to_owned()
            ),
            row![
                tool_button(
                    Icon::Scale,
                    "Gray world: make the midtones neutral",
                    (!gray_world).then_some(Message::GrayWorldToggled(true)),
                ),
                tool_button(
                    Icon::Film,
                    "Apply to roll: all frames get this gray-world setting",
                    Some(Message::ApplyGrayWorldToRoll),
                ),
                tool_button(
                    Icon::RotateCcw,
                    "Reset gray world to off",
                    gray_world.then_some(Message::GrayWorldToggled(false)),
                ),
            ]
            .spacing(8),
        ]
        .spacing(4);
        // White balance has no meaning for a B&W film.
        let mut controls = if self.roll.film.is_gray() {
            column![exposure, text("Double click: reset.").size(12)]
        } else {
            column![
                exposure,
                white_balance,
                text(
                    "Horizontal: blue to yellow. Vertical: green to magenta. Double click: reset."
                )
                .size(12),
            ]
        }
        .spacing(12);
        // Gray world makes the midtones of a slide neutral; a negative gets
        // its balance from the film base and the end points.
        if self.roll.film.is_slide() {
            controls = controls.push(gray_world);
        }
        if self.selection.len() > 1 {
            controls = controls.push(wide_icon_button(
                Icon::Copy,
                "Apply to selected frames",
                Some(Message::ApplyCorrectionsToSelected),
            ));
        }
        controls.into()
    }

    /// The corrections of the frame on screen; zero without a frame.
    fn corrections(&self) -> Corrections {
        self.current_frame()
            .map(|frame| effective_params(&self.roll, frame).corrections)
            .unwrap_or_default()
    }

    /// The tone curve graph of the frame on screen, the filmic sliders, and
    /// the "Apply to roll" and reset buttons.
    fn curve_controls(&self) -> Element<'_, Message> {
        let filmic = self.curve_editor.curve().filmic;
        let has_own = self
            .current_frame()
            .is_some_and(|frame| frame.overrides.curve.is_some());
        let any_own = self
            .roll
            .frames
            .iter()
            .any(|frame| frame.overrides.curve.is_some());
        let reset = self.curve_reset();
        column![
            container(self.curve_editor.view().map(Message::Curve))
                .width(Length::Fill)
                .height(CURVE_HEIGHT),
            filmic_slider("Contrast", 1.0..=8.0, filmic.contrast, move |contrast| {
                FilmicCurve { contrast, ..filmic }
            }),
            filmic_slider("Toe", 0.0..=1.0, filmic.toe, move |toe| FilmicCurve {
                toe,
                ..filmic
            }),
            filmic_slider("Shoulder", 0.0..=1.0, filmic.shoulder, move |shoulder| {
                FilmicCurve { shoulder, ..filmic }
            }),
            filmic_slider("Pivot", 0.01..=0.99, filmic.pivot, move |pivot| {
                FilmicCurve { pivot, ..filmic }
            }),
            text(if has_own { "This frame" } else { "Roll" })
                .size(12)
                .color(MUTED),
            row![
                tool_button(
                    Icon::Film,
                    "Apply to roll: all frames get this curve",
                    any_own.then_some(Message::ApplyCurveToRoll),
                ),
                tool_button(
                    Icon::RotateCcw,
                    reset.map_or("Reset curve", |(_, tip)| tip),
                    reset.map(|_| Message::ResetCurve),
                ),
            ]
            .spacing(8),
            text("Click to add a point, drag to move it, right click to remove it.").size(12),
        ]
        .spacing(8)
        .into()
    }

    /// What "Reset curve" changes, with its tooltip: the curve of the frame
    /// on screen if it has its own (back to the roll curve), else the roll
    /// curve (`None`: back to the default curve). `None` if both are the
    /// default.
    fn curve_reset(&self) -> Option<(Option<usize>, &'static str)> {
        let frame = self.current_frame()?;
        if frame.overrides.curve.is_some() {
            Some((Some(self.wanted.frame), "Reset to the curve of the roll"))
        } else if self.roll.curve != ToneCurve::default() {
            Some((None, "Reset the roll to the default curve"))
        } else {
            None
        }
    }

    /// Shows the curve of the frame on screen and the luminance histogram
    /// of its positive, if it is on screen.
    fn refresh_curve(&mut self) {
        if let Some(frame) = self.current_frame() {
            let curve = frame_curve(&self.roll, frame).clone();
            if *self.curve_editor.curve() != curve {
                self.curve_editor.set_curve(curve);
            }
        }
        let luminance = self
            .shown
            .as_ref()
            .filter(|shown| shown.request.frame == self.wanted.frame)
            .and_then(|shown| shown.luminance.clone());
        self.curve_editor.set_luminance(luminance);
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
            button(text("Accept").center().width(Length::Fill))
                .width(Length::Fill)
                .on_press(Message::AcceptDetection),
        ]
        .spacing(8)
        .into()
    }

    /// The mask of the user and the brush of the frame on screen.
    fn manual_controls(&self) -> Element<'_, Message> {
        let brush_button = |brush, glyph, label| self.brush_button(brush, glyph, label);
        let (min, max) = BRUSH_RADIUS_RANGE;
        let size = column![
            value_row("Size (px)", format!("{:.0}", self.brush_radius)),
            slider(min.ln()..=max.ln(), self.brush_radius.ln(), |log| {
                Message::BrushRadiusChanged(log.exp())
            })
            .step(BRUSH_LOG_STEP),
        ]
        .spacing(4);
        column![
            mask_toggler(&self.dust_overlay, MarkKind::Added),
            row![
                brush_button(Brush::Add, Icon::Brush, "Repair"),
                brush_button(Brush::Remove, Icon::Eraser, "Keep"),
            ]
            .spacing(4),
            size,
            text(
                "Repair: the app fills the marked area (yellow mask). Keep: detected \
                 defects there stay. Click: one spot. Drag: a stroke. Wheel: zoom. \
                 [ and ]: size.",
            )
            .size(12),
        ]
        .spacing(8)
        .into()
    }

    /// A button that turns `brush` on, or off if it is on.
    fn brush_button(&self, brush: Brush, glyph: Icon, label: &'static str) -> Element<'_, Message> {
        let style = if self.brush == Some(brush) {
            theme::segment_on
        } else {
            theme::segment_off
        };
        button(
            container(
                row![icon(glyph), text(label)]
                    .spacing(6)
                    .align_y(iced::Center),
            )
            .center_x(Length::Fill),
        )
        .width(Length::Fill)
        .style(style)
        .on_press(Message::BrushSelected(brush))
        .into()
    }

    /// The tools that draw the detection areas of the frame on screen, and
    /// the button that removes them.
    fn area_controls(&self) -> Element<'_, Message> {
        let has_areas = self
            .current_frame()
            .is_some_and(|frame| !frame.overrides.manual_dust.areas.is_empty());
        column![
            row![
                self.brush_button(Brush::Include, Icon::SquarePlus, "Include"),
                self.brush_button(Brush::Exclude, Icon::SquareMinus, "Exclude"),
            ]
            .spacing(4),
            wide_icon_button(
                Icon::Trash2,
                "Clear areas",
                has_areas.then_some(Message::AreasCleared)
            ),
            text(
                "Drag a rectangle. Include: only defects in these areas are repaired. \
                 Exclude: defects mostly in these areas stay.",
            )
            .size(12)
            .color(MUTED),
        ]
        .spacing(4)
        .into()
    }

    /// The defect detection switch of the frame on screen, the switch of
    /// its mask, the notes of the detector, and one switch and sensitivity
    /// per defect class.
    fn automatic_controls(&self) -> Element<'_, Message> {
        let defects = self
            .current_frame()
            .and_then(|frame| frame.overrides.defects);
        let switches = row![
            toggler(defects.is_some())
                .label("Detect")
                .on_toggle(|on| Message::DefectsChanged(on.then(DefectSettings::default)))
                .width(Length::Fill),
            mask_toggler(&self.dust_overlay, MarkKind::Detected),
        ]
        .spacing(8);
        let mut controls = column![switches].spacing(8);
        let notes = self.dust_spots().map_or(&[][..], DustSpots::flags);
        for note in notes.iter().map(|&flag| flag_text(flag)) {
            controls = controls.push(text(note).size(12).color(MUTED));
        }
        let Some(settings) = defects else {
            return controls.into();
        };
        controls = controls.push(self.area_controls());
        type Field = fn(&mut DefectSettings) -> &mut ClassSettings;
        let classes: [(&str, Field); 3] = [
            ("Dust", |settings| &mut settings.dust),
            ("Hairs", |settings| &mut settings.hair),
            ("Scratches", |settings| &mut settings.scratch),
        ];
        for (label, field) in classes {
            let class = *field(&mut settings.clone());
            let changed = move |class: ClassSettings| {
                let mut settings = settings;
                *field(&mut settings) = class;
                Message::DefectsChanged(Some(settings))
            };
            let sensitivities = Sensitivity::ALL.map(|sensitivity| {
                theme::segment(
                    sensitivity.to_string(),
                    class.sensitivity == sensitivity,
                    changed(ClassSettings {
                        sensitivity,
                        ..class
                    }),
                )
            });
            controls = controls.push(
                column![
                    toggler(class.enabled)
                        .label(label)
                        .on_toggle(move |enabled| changed(ClassSettings { enabled, ..class })),
                    row(sensitivities).spacing(4),
                ]
                .spacing(4),
            );
        }
        controls.into()
    }

    /// Gives the frame on screen the defect detection `defects`, as one undo
    /// step. The manual spots stay.
    fn set_defects(&self, defects: Option<DefectSettings>) -> Action<Message> {
        let Some(frame) = self.current_frame() else {
            return Action::None;
        };
        if frame.overrides.defects == defects {
            return Action::None;
        }
        let overrides = FrameOverrides {
            defects,
            ..frame.overrides.clone()
        };
        Action::Edit(Command::set_overrides([self.wanted.frame], &overrides))
    }

    /// The dust overlay shows on the positive of the frame on screen while
    /// the mask or a brush is on.
    fn shows_dust_overlay(&self, shown: &Shown) -> bool {
        self.dust_spots()
            .is_some_and(|_| shown.request.stage == Stage::After)
            && (self.dust_overlay.shows(MarkKind::Detected)
                || self.dust_overlay.shows(MarkKind::Added)
                || self.brush.is_some())
    }

    /// The dust spots of the positive of the frame on screen; `None` if it
    /// does not show.
    fn dust_spots(&self) -> Option<&DustSpots> {
        self.shown
            .as_ref()
            .filter(|shown| shown.request.frame == self.wanted.frame)
            .and_then(|shown| shown.dust.as_ref())
    }

    fn set_brush(&mut self, brush: Option<Brush>) {
        self.brush = brush;
        self.dust_overlay
            .set_tool(brush.map(|brush| match brush.area_kind() {
                Some(kind) => Tool::Area {
                    include: kind == AreaKind::Include,
                },
                None => Tool::Disc(DiscTool {
                    radius: self.brush_radius,
                    repairs: brush == Brush::Add,
                }),
            }));
    }

    /// Shows the dust spots of the frame on screen with the manual spots of
    /// the roll, so a brush stroke shows before the next render.
    fn refresh_dust_marks(&mut self) {
        let (Some(spots), Some(frame)) = (self.dust_spots(), self.current_frame()) else {
            self.dust_overlay.set_marks(Vec::new());
            self.dust_overlay.set_areas(Vec::new());
            return;
        };
        let manual = &frame.overrides.manual_dust;
        let mark = |disc: inverso_engine::Disc, pixels, kind, label| Mark {
            center: Point::new(disc.x, disc.y),
            radius: disc.radius,
            pixels,
            kind,
            label,
        };
        // A spot that the user keeps is not repaired, so it has no mark.
        let detected = spots
            .detected(manual)
            .into_iter()
            .filter(|spot| spot.repaired)
            .map(|spot| {
                let pixels = spot
                    .pixels
                    .iter()
                    .map(|p| Rectangle::new(Point::new(p.x, p.y), Size::new(p.width, p.height)))
                    .collect();
                mark(
                    spot.disc,
                    pixels,
                    MarkKind::Detected,
                    class_label(spot.class),
                )
            });
        let added = manual
            .added
            .iter()
            .map(|spot| mark(spots.disc(spot), Vec::new(), MarkKind::Added, None));
        let marks = detected.chain(added).collect();
        let areas = manual
            .areas
            .iter()
            .map(|area| AreaOutline {
                corners: spots.area_corners(area).map(|(x, y)| Point::new(x, y)),
                include: area.kind == AreaKind::Include,
            })
            .collect();
        self.dust_overlay.set_marks(marks);
        self.dust_overlay.set_areas(areas);
    }

    /// Adds the detection area from `from` to `to` (opposite corners in
    /// pixels of the full-resolution positive), as one undo step.
    fn add_area(&self, from: Point, to: Point) -> Action<Message> {
        let (Some(kind), Some(spots), Some(frame)) = (
            self.brush.and_then(Brush::area_kind),
            self.dust_spots(),
            self.current_frame(),
        ) else {
            return Action::None;
        };
        let mut overrides = frame.overrides.clone();
        overrides
            .manual_dust
            .areas
            .push(spots.area_at(kind, (from.x, from.y), (to.x, to.y)));
        Action::Edit(Command::set_overrides([self.wanted.frame], &overrides))
    }

    /// Removes all detection areas of the frame on screen, as one undo step.
    fn clear_areas(&self) -> Action<Message> {
        let Some(frame) = self.current_frame() else {
            return Action::None;
        };
        if frame.overrides.manual_dust.areas.is_empty() {
            return Action::None;
        }
        let mut overrides = frame.overrides.clone();
        overrides.manual_dust.areas.clear();
        Action::Edit(Command::set_overrides([self.wanted.frame], &overrides))
    }

    /// Marks a finished spot or stroke: the discs at `points` (pixels of
    /// the full-resolution positive). One spot or stroke is one undo step,
    /// and the frame renders again once, after the stroke.
    fn paint(&self, points: &[Point]) -> Action<Message> {
        let (Some(brush), Some(spots), Some(frame)) =
            (self.brush, self.dust_spots(), self.current_frame())
        else {
            return Action::None;
        };
        let radius = self.brush_radius;
        let marked = points
            .iter()
            .map(|point| spots.spot_at(point.x, point.y, radius));
        let mut overrides = frame.overrides.clone();
        let manual = &mut overrides.manual_dust;
        match brush {
            Brush::Include | Brush::Exclude => return Action::None,
            Brush::Add => manual.added.extend(marked),
            Brush::Remove => {
                // Added spots under the tool go; detected spots stay as
                // image detail.
                manual.added.retain(|added| {
                    let disc = spots.disc(added);
                    let center = Point::new(disc.x, disc.y);
                    points
                        .iter()
                        .all(|point| center.distance(*point) > disc.radius + radius)
                });
                manual.removed.extend(marked);
            }
        }
        Action::Edit(Command::set_overrides([self.wanted.frame], &overrides))
    }

    /// Sets the brush radius in the limits of the brush size.
    fn set_brush_radius(&mut self, radius: f32) {
        let (min, max) = BRUSH_RADIUS_RANGE;
        self.brush_radius = radius.round().clamp(min, max);
        self.set_brush(self.brush);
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
            self.eyedropper_overlay.set_viewport(viewport, shown.size);
            self.dust_overlay.set_viewport(viewport, shown.size);
        }
        // shortcut: renders the full frame, not only the visible part; render tiles if the full render is too slow.
        let actual_size = viewport.chosen_scale().is_some_and(|scale| scale >= 1.0);
        if actual_size && !self.wanted.full_resolution && !self.uses_gpu_view(self.wanted) {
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
        self.refresh_curve();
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
        let gpu_view = self.uses_gpu_view(request);
        render(self.engine.clone(), self.roll.clone(), request, gpu_view)
    }

    /// Shows a finished render, unless the user asked for another image
    /// while it ran. Then starts the waiting request.
    fn finish(&mut self, request: Request, result: Result<Shown, String>) -> Action<Message> {
        if self.running == Some(request) {
            self.running = None;
            self.detecting = false;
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
        self.eyedropper_overlay
            .set_viewport(self.viewport, shown.size);
        self.dust_overlay.set_viewport(self.viewport, shown.size);
        if let Some(histogram) = shown.histogram.clone() {
            self.density = Some((shown.request.frame, histogram));
        }
        self.shown = Some(shown);
        if let Some(crop) = self.current_crop() {
            self.overlay.set_crop(crop);
        }
        self.sync_fields();
        self.refresh_histogram();
        self.refresh_curve();
        self.refresh_dust_marks();
    }

    fn key(&mut self, event: keyboard::Event) -> Action<Message> {
        let keyboard::Event::KeyPressed { key, .. } = event else {
            return Action::None;
        };
        let named = match key {
            Key::Named(named) => named,
            // The brush size keys work only while a brush is on, so they do
            // not change it while the user types in a field.
            Key::Character(character) if self.brush.is_some() => {
                return match character.as_str() {
                    "[" => self.update(Message::BrushResized(1.0 / BRUSH_STEP)),
                    "]" => self.update(Message::BrushResized(BRUSH_STEP)),
                    _ => Action::None,
                };
            }
            _ => return Action::None,
        };
        match named {
            Named::Escape if self.menu_open => self.update(Message::MenuToggled(false)),
            Named::Escape if self.eyedropper => self.update(Message::EyedropperToggled(false)),
            Named::Escape if self.brush.is_some() => {
                self.set_brush(None);
                Action::None
            }
            Named::ArrowLeft => self.update(Message::Previous),
            Named::ArrowRight => self.update(Message::Next),
            Named::Escape => self.update(Message::BackToGrid),
            _ => Action::None,
        }
    }
}

/// Renders the image of `request` on its own thread, because the CPU work
/// must not block the async executor of the window. The stream tells when
/// the render waits for the defect detection, and ends with the image.
fn render(engine: Engine, roll: Roll, request: Request, gpu_view: bool) -> Task<Message> {
    let (sender, receiver) = mpsc::unbounded();
    thread::spawn(move || {
        let detecting = |progress: Progress| {
            if progress.step == Step::Defects && progress.done == 0 {
                // The send fails only when the screen is closed.
                _ = sender.unbounded_send(Message::DetectingDefects(request));
            }
        };
        let result = render_image(&engine, &roll, request, gpu_view, detecting);
        if let Ok((_, Some(notice))) = &result {
            _ = sender.unbounded_send(Message::GpuFailed(notice.text().to_owned()));
        }
        let result = result.map(|(shown, _)| shown);
        _ = sender.unbounded_send(Message::Rendered(request, result));
    });
    Task::run(receiver, std::convert::identity)
}

/// Runs `work` on its own thread, because the CPU work must not block the
/// async executor of the window.
async fn on_thread<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let (sender, receiver) = oneshot::channel();
    thread::spawn(move || _ = sender.send(work()));
    receiver
        .await
        .unwrap_or_else(|_| Err("the background work stopped unexpectedly".to_owned()))
}

/// A panel section that works only on the negative: on the print it is
/// locked, with `reason` and a button that switches to the negative.
fn negative_only<'a>(
    before: bool,
    section: impl Into<Element<'a, Message>>,
    reason: &'a str,
) -> Element<'a, Message> {
    if before {
        section.into()
    } else {
        theme::locked(
            section,
            reason,
            "Switch to Negative",
            Message::BeforeToggled(true),
        )
    }
}

/// The buttons that turn the frame on screen (first row) and flip it
/// (second row).
fn orientation_controls<'a>() -> Element<'a, Message> {
    column![
        row![
            tool_button(
                Icon::RotateCcwSquare,
                "Rotate left",
                Some(Message::Orient(Turn::Left))
            ),
            tool_button(
                Icon::RotateCwSquare,
                "Rotate right",
                Some(Message::Orient(Turn::Right))
            ),
        ]
        .spacing(8),
        row![
            tool_button(
                Icon::FlipVertical2,
                "Flip horizontally",
                Some(Message::Orient(Turn::FlipHorizontally)),
            ),
            tool_button(
                Icon::FlipHorizontal2,
                "Flip vertically",
                Some(Message::Orient(Turn::FlipVertically)),
            ),
        ]
        .spacing(8),
    ]
    .spacing(8)
    .into()
}

/// The switch that shows the mask of `kind`.
fn mask_toggler(overlay: &DustOverlay, kind: MarkKind) -> Element<'_, Message> {
    toggler(overlay.shows(kind))
        .label("Mask")
        .on_toggle(move |show| Message::MaskToggled(kind, show))
        .width(Length::Fill)
        .into()
}

/// The short note for a frame-level note of the defect detector.
fn flag_text(flag: DefectFlag) -> &'static str {
    match flag {
        DefectFlag::StarFieldSuspected => "Many small spots in dark areas: some dust may stay.",
        DefectFlag::HighTextureFrame => "Busy texture: some defects may be missed.",
    }
}

/// The class label of a detected region on the mask: dust, the most
/// common class, has none.
fn class_label(class: DefectClass) -> Option<&'static str> {
    match class {
        DefectClass::Dust => None,
        DefectClass::Hair => Some("Hair"),
        DefectClass::Scratch(_) => Some("Scratch"),
    }
}

/// A panel section that works only on the print: on the negative it is
/// locked, with `reason` and a button that switches to the print.
fn print_only<'a>(
    before: bool,
    section: impl Into<Element<'a, Message>>,
    reason: &'a str,
) -> Element<'a, Message> {
    if before {
        theme::locked(
            section,
            reason,
            "Switch to Print",
            Message::BeforeToggled(false),
        )
    } else {
        section.into()
    }
}

/// Renders the image of `request`. Also gives why the GPU failed, if the
/// CPU made a step of the image. With `gpu_view`, the print is not
/// converted here: the window GPU converts it at full size.
fn render_image(
    engine: &Engine,
    roll: &Roll,
    request: Request,
    gpu_view: bool,
    progress: impl Fn(Progress),
) -> Result<(Shown, Option<GpuNotice>), String> {
    // On the GPU view a slider change converts only on the GPU, so the
    // full size costs no more than a preview.
    let size = if request.full_resolution || gpu_view {
        RenderSize::Full
    } else {
        RenderSize::LongSide(PREVIEW_LONG_SIDE)
    };
    tracing::info!(?request, gpu_view, "rendering frame");
    if gpu_view {
        let (view, histogram) = engine
            .view(roll, request.frame, size, progress)
            .map_err(error_text)?;
        let shown = Shown {
            request,
            picture: Picture::Gpu(GpuPicture::new(&view)),
            size: Size::new(view.full_width as f32, view.full_height as f32),
            histogram: Some(Box::new(histogram)),
            luminance: Some(luminance_bins(&view.preview)),
            dust: view.dust,
        };
        return Ok((shown, view.gpu_notice));
    }
    let (rendered, rgba, histogram, luminance) = match request.stage {
        Stage::Before => {
            let rendered = engine
                .render_negative(roll, request.frame, size)
                .map_err(error_text)?;
            let rgba = to_rgba_preview(&rendered.image);
            (rendered, rgba, None, None)
        }
        Stage::After => {
            let (rendered, histogram) = engine
                .render_with_histogram(roll, request.frame, size, progress)
                .map_err(error_text)?;
            let rgba = encoded_to_rgba(&rendered.image);
            let luminance = luminance_bins(&rendered.image);
            (rendered, rgba, Some(Box::new(histogram)), Some(luminance))
        }
    };
    let shown = Shown {
        request,
        picture: Picture::Image(image::Handle::from_rgba(
            rgba.width,
            rgba.height,
            rgba.pixels,
        )),
        size: Size::new(rendered.full_width as f32, rendered.full_height as f32),
        histogram,
        luminance,
        dust: rendered.dust,
    };
    Ok((shown, rendered.gpu_notice))
}

/// The density axis of the histogram: the densities of all channels
/// without the extreme tails, and all `points`, with some free space.
fn density_axis(histogram: &DensityHistogram, points: &[DensityRange; CHANNELS]) -> Axis {
    let (mut min, mut max) = (f32::INFINITY, f32::NEG_INFINITY);
    for (channel, range) in points.iter().enumerate() {
        let low = histogram.percentile(channel, HISTOGRAM_TAIL);
        let high = histogram.percentile(channel, 1.0 - HISTOGRAM_TAIL);
        for density in [low, high].into_iter().flatten() {
            (min, max) = (min.min(density), max.max(density));
        }
        (min, max) = (min.min(range.start), max.max(range.end));
    }
    let padding = (max - min).max(MIN_HISTOGRAM_SPAN) * HISTOGRAM_PADDING;
    Axis {
        min: min - padding,
        max: (max + padding).max(min + MIN_HISTOGRAM_SPAN),
    }
}

/// The bars of the histogram along `axis`.
fn display_bins(histogram: &DensityHistogram, axis: Axis) -> [[u32; HISTOGRAM_BINS]; CHANNELS] {
    let mut bins = [[0; HISTOGRAM_BINS]; CHANNELS];
    let resampled = histogram.resample(axis.min, axis.max, HISTOGRAM_BINS);
    for (index, counts) in resampled.iter().enumerate() {
        for (channel, &count) in counts.iter().enumerate() {
            bins[channel][index] = u32::try_from(count).unwrap_or(u32::MAX);
        }
    }
    bins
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
        text(label).size(13),
        row![
            button(icon(Icon::Minus)).on_press_maybe(on(minus)),
            text_input("", value)
                .on_input_maybe(on_input)
                .on_submit_maybe(on(on_submit))
                .width(Length::Fill),
            button(icon(Icon::Plus)).on_press_maybe(on(plus)),
        ]
        .spacing(4),
    ]
    .spacing(4)
    .into()
}

/// A labeled slider of one filmic parameter with its value. Each move
/// sends the curve that `with` makes from the new value.
/// A label with its value at the right.
fn value_row<'a>(label: &'a str, value: String) -> Element<'a, Message> {
    row![
        text(label).size(12),
        space::horizontal(),
        text(value).font(MONO).size(12),
    ]
    .into()
}

fn filmic_slider<'a>(
    label: &'a str,
    range: std::ops::RangeInclusive<f32>,
    value: f32,
    with: impl Fn(f32) -> FilmicCurve + 'a,
) -> Element<'a, Message> {
    column![
        value_row(label, format!("{value:.2}")),
        slider(range, value, move |value| Message::FilmicChanged(with(
            value
        )))
        .step(FILMIC_STEP)
        .on_release(Message::FilmicReleased),
    ]
    .spacing(2)
    .into()
}

/// The menu commands: the menu closes when the user picks one.
fn is_menu_command(message: &Message) -> bool {
    matches!(
        message,
        Message::CopySettings
            | Message::PasteSettings
            | Message::ResetToAutomatic
            | Message::ApplyToRoll
    )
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
    use inverso_core::{FilmBase, LinearImage, NegativeParams, NormRect};
    use inverso_project::{FilmFormat, FilmType, Frame};

    use crate::widgets::histogram::MarkerMoved;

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
            picture: Picture::Image(image::Handle::from_rgba(1, 1, vec![0; 4])),
            size: Size::new(3000.0, 2000.0),
            histogram: (request.stage == Stage::After).then(Box::default),
            luminance: None,
            dust: (request.stage == Stage::After)
                .then(|| DustSpots::undetected((3000, 2000), None)),
        };
        Message::Rendered(request, Ok(shown))
    }

    fn analyzed_roll(frames: u32) -> Roll {
        let mut roll = roll(frames);
        roll.negative = Some(NegativeParams {
            film_base: FilmBase::try_new([0.8, 0.5, 0.3]).unwrap(),
            end_points: EndPoints::Rgb([DensityRange::new(0.2, 2.0); CHANNELS]),
            reference_exposure: None,
        });
        roll
    }

    #[test]
    fn previous_and_next_stay_in_the_roll() {
        let (mut state, _) = State::open(roll(2), 0, HashMap::new(), Engine::default(), false);
        let _ = state.update(Message::Previous);
        assert_eq!(state.frame(), 0);
        let _ = state.update(Message::Next);
        let _ = state.update(Message::Next);
        assert_eq!(state.frame(), 1);
        assert_eq!(state.wanted, request(1, Stage::After, false));
    }

    #[test]
    fn only_one_render_runs_and_stale_results_are_dropped() {
        let (mut state, _) = State::open(roll(3), 0, HashMap::new(), Engine::default(), false);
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
        let (mut state, _) = State::open(roll(1), 0, HashMap::new(), Engine::default(), false);
        let action = state.update(Message::Rendered(
            request(0, Stage::After, false),
            Err("cannot decode".to_owned()),
        ));
        assert!(matches!(action, Action::Error(error) if error == "cannot decode"));
        assert_eq!(state.running, None);
    }

    #[test]
    fn zoom_to_actual_pixels_asks_for_full_resolution() {
        let (mut state, _) = State::open(roll(1), 0, HashMap::new(), Engine::default(), false);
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
        let (mut state, _) = State::open(roll(2), 0, HashMap::new(), Engine::default(), false);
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
        let (mut state, _) = State::open(roll(2), 0, HashMap::new(), Engine::default(), false);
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
        // Escape closes an open menu first, then goes back to the grid.
        let _ = state.update(Message::MenuToggled(true));
        assert!(!matches!(
            state.update(key(Named::Escape)),
            Action::Navigate(_)
        ));
        assert!(!state.menu_open);
        assert!(matches!(
            state.update(key(Named::Escape)),
            Action::Navigate(Destination::RollGrid)
        ));
    }

    #[test]
    fn menu_command_closes_the_menu() {
        let (mut state, _) = State::open(roll(1), 0, HashMap::new(), Engine::default(), false);
        let _ = state.update(Message::MenuToggled(true));
        assert!(matches!(
            state.update(Message::CopySettings),
            Action::CopySettings(0)
        ));
        assert!(!state.menu_open);
    }

    #[test]
    fn a_sampled_film_base_goes_to_the_frame_it_was_picked_on() {
        let (mut state, _) = State::open(roll(2), 1, HashMap::new(), Engine::default(), false);
        let base = FilmBase::try_new([0.8, 0.5, 0.3]).unwrap();

        let Action::Edit(mut command) = state.update(Message::BaseSampled(1, Ok(base))) else {
            panic!("a measured film base is an edit");
        };
        command.apply(&mut state.roll);

        assert_eq!(state.roll.frames[1].overrides.film_base, Some(base));
        assert_eq!(state.roll.frames[0].overrides.film_base, None);
        assert!(!state.sampling);
    }

    #[test]
    fn apply_film_base_to_roll_asks_first_and_builds_from_the_roll() {
        let (mut state, _) = State::open(roll(3), 1, HashMap::new(), Engine::default(), false);
        let base = FilmBase::try_new([0.8, 0.5, 0.3]).unwrap();
        state.roll.frames[1].overrides.film_base = Some(base);

        let Action::ApplyToRoll { frame, build, .. } = state.update(Message::ApplyFilmBaseToRoll)
        else {
            panic!("apply to roll asks the user first");
        };
        assert_eq!(state.roll.frames[0].overrides.film_base, None);
        build(&state.roll, frame).unwrap().apply(&mut state.roll);

        assert!(
            state
                .roll
                .frames
                .iter()
                .all(|frame| frame.overrides.film_base == Some(base))
        );
    }

    #[test]
    fn gray_world_toggles_on_the_frame_and_applies_to_the_roll() {
        let (mut state, _) = State::open(roll(3), 1, HashMap::new(), Engine::default(), false);

        let Action::Edit(mut on) = state.update(Message::GrayWorldToggled(true)) else {
            panic!("the toggle is one undo step");
        };
        on.apply(&mut state.roll);
        assert_eq!(state.roll.frames[1].overrides.gray_world, Some(true));
        assert_eq!(state.roll.frames[0].overrides.gray_world, None);
        let Action::ApplyToRoll { frame, build, .. } = state.update(Message::ApplyGrayWorldToRoll)
        else {
            panic!("apply to roll asks the user first");
        };
        build(&state.roll, frame).unwrap().apply(&mut state.roll);
        assert!(
            state
                .roll
                .frames
                .iter()
                .all(|frame| frame.overrides.gray_world == Some(true))
        );
        let Action::Edit(mut off) = state.update(Message::GrayWorldToggled(false)) else {
            panic!("the toggle is one undo step");
        };
        off.apply(&mut state.roll);

        assert!(state.roll.frames[1].overrides.is_empty());
    }

    #[test]
    fn the_white_balance_pad_drags_and_a_double_click_resets() {
        let (mut state, _) = State::open(roll(2), 1, HashMap::new(), Engine::default(), false);

        let moved = Message::WhiteBalance(XyPadEvent::Moved(Point::new(0.5, -0.25)));
        let Action::Drag(mut command) = state.update(moved) else {
            panic!("the pad moves as a drag");
        };
        command.apply(&mut state.roll);
        assert_eq!(state.corrections().temperature, 0.5);
        assert_eq!(state.corrections().tint, -0.25);
        let Action::Edit(mut reset) = state.update(Message::ResetWhiteBalance) else {
            panic!("the reset is one undo step");
        };
        reset.apply(&mut state.roll);

        assert!(state.roll.frames[1].overrides.is_empty());
    }

    #[test]
    fn apply_to_selected_gives_the_selection_the_corrections_of_the_frame() {
        let (mut state, _) = State::open(roll(4), 0, HashMap::new(), Engine::default(), false);
        state.roll.frames[0].overrides.exposure = Some(0.75);
        state.set_selection(vec![0, 2, 3]);

        let Action::Edit(mut command) = state.update(Message::ApplyCorrectionsToSelected) else {
            panic!("apply to selected is one undo step");
        };
        command.apply(&mut state.roll);

        let exposures: Vec<_> = state
            .roll
            .frames
            .iter()
            .map(|f| f.overrides.exposure)
            .collect();
        assert_eq!(exposures, [Some(0.75), None, Some(0.75), Some(0.75)]);
    }

    #[test]
    fn a_shifted_histogram_keeps_the_axis_of_the_same_frame() {
        let histogram = |shift: f32| {
            let data = [0.5, 1.0, 1.5]
                .into_iter()
                .flat_map(|density| [density + shift; CHANNELS])
                .collect();
            let mut histogram = DensityHistogram::default();
            histogram.add(&LinearImage::try_new(3, 1, data).unwrap());
            Box::new(histogram)
        };
        let (mut state, _) = State::open(
            analyzed_roll(2),
            0,
            HashMap::new(),
            Engine::default(),
            false,
        );
        state.density = Some((0, histogram(0.0)));
        state.refresh_histogram();
        let first = state.axis.unwrap();

        // A new film base shifts all densities: the axis must not follow.
        state.density = Some((0, histogram(0.1)));
        state.refresh_histogram();
        let shifted = state.axis.unwrap();
        assert!(
            shifted.min <= first.min && shifted.max >= first.max,
            "{first:?} {shifted:?}"
        );

        // Another frame starts with its own axis, fitted to its data.
        state.density = Some((1, histogram(2.0)));
        state.wanted.frame = 1;
        state.refresh_histogram();
        let fresh = density_axis(&histogram(2.0), &state.end_points().unwrap().channels());
        let axis = state.axis.unwrap();
        assert_eq!((axis.min, axis.max), (fresh.min, fresh.max));
    }

    #[test]
    fn density_axis_holds_the_data_and_the_end_points() {
        let data = [0.5, 1.0, 1.5]
            .into_iter()
            .flat_map(|density| [density; CHANNELS])
            .collect();
        let mut histogram = DensityHistogram::default();
        histogram.add(&LinearImage::try_new(3, 1, data).unwrap());
        let mut points = [DensityRange::new(0.8, 1.2); CHANNELS];
        points[2].end = 2.0;

        let axis = density_axis(&histogram, &points);

        assert!(axis.min < 0.5 && axis.position(0.5) > 0.0, "{axis:?}");
        assert!(axis.max > 2.0 && axis.position(2.0) < 1.0, "{axis:?}");
        let bins = display_bins(&histogram, axis);
        assert_eq!(bins[0].iter().sum::<u32>(), 3);
    }

    #[test]
    fn a_marker_drag_edits_the_frame_and_keeps_the_axis() {
        let (mut state, _) = State::open(
            analyzed_roll(2),
            1,
            HashMap::new(),
            Engine::default(),
            false,
        );
        let _ = state.update(rendered(request(1, Stage::After, false)));
        let axis = state.axis.expect("the histogram shows after a render");

        let moved = MarkerMoved {
            channel: 0,
            marker: Marker::End,
            position: 0.9,
        };
        let Action::Drag(mut command) =
            state.update(Message::Histogram(HistogramEvent::Moved(moved)))
        else {
            panic!("a marker drag is a drag edit");
        };
        let mut roll = state.roll.clone();
        command.apply(&mut roll);
        let _ = state.set_roll(roll, &[1]);
        // A new render during the drag does not move the axis.
        let _ = state.update(rendered(request(1, Stage::After, false)));

        let points = state.roll.frames[1]
            .overrides
            .end_points
            .unwrap()
            .channels();
        assert!((points[0].end - axis.value(0.9)).abs() < 1e-5);
        assert_eq!(points[1], DensityRange::new(0.2, 2.0));
        assert_eq!(state.roll.end_points, None);
        assert_eq!(state.axis, Some(axis));
        assert!(matches!(
            state.update(Message::Histogram(HistogramEvent::Released)),
            Action::DragEnd
        ));
    }

    #[test]
    fn reset_end_points_clears_the_frame_first_then_the_roll() {
        let mut roll = analyzed_roll(2);
        let points = Some(EndPoints::Rgb([DensityRange::new(0.3, 1.5); CHANNELS]));
        roll.end_points = points;
        roll.frames[0].overrides.end_points = points;
        let (mut state, _) = State::open(roll, 0, HashMap::new(), Engine::default(), false);

        // First back to the roll end points, then the roll back to automatic.
        for (roll_points, frame_points) in [(points, None), (None, None)] {
            let Action::Edit(mut command) = state.update(Message::ResetEndPoints) else {
                panic!("the reset is an edit");
            };
            command.apply(&mut state.roll);
            assert_eq!(state.roll.end_points, roll_points);
            assert_eq!(state.roll.frames[0].overrides.end_points, frame_points);
        }
        assert!(matches!(
            state.update(Message::ResetEndPoints),
            Action::None
        ));
    }

    #[test]
    fn a_curve_point_drag_edits_the_frame_curve_and_shows_it() {
        let (mut state, _) = State::open(
            analyzed_roll(2),
            1,
            HashMap::new(),
            Engine::default(),
            false,
        );
        let _ = state.update(rendered(request(1, Stage::After, false)));
        assert!(state.curve_editor.curve().points.is_empty());

        let added = Message::Curve(CurveEvent::PointAdded(Point::new(0.4, 0.3)));
        let Action::Drag(mut command) = state.update(added) else {
            panic!("a new point starts a drag edit");
        };
        let mut roll = state.roll.clone();
        command.apply(&mut roll);
        let _ = state.set_roll(roll, &[1]);

        let frame_curve = state.roll.frames[1].overrides.curve.clone().unwrap();
        assert_eq!(frame_curve.points.len(), 1);
        assert_eq!(state.curve_editor.curve(), &frame_curve);
        assert_eq!(state.roll.frames[0].overrides.curve, None);
        assert!(matches!(
            state.update(Message::Curve(CurveEvent::Released)),
            Action::DragEnd
        ));
        assert!(matches!(
            state.update(Message::Curve(CurveEvent::PointRemoved(1))),
            Action::Edit(_)
        ));
    }

    #[test]
    fn reset_curve_clears_the_frame_first_then_the_roll() {
        let mut roll = analyzed_roll(2);
        let mut curve = ToneCurve::default();
        curve.filmic.contrast = 3.0;
        roll.curve = curve.clone();
        roll.frames[0].overrides.curve = Some(curve.clone());
        let (mut state, _) = State::open(roll, 0, HashMap::new(), Engine::default(), false);

        for (roll_curve, frame_curve) in [(curve, None), (ToneCurve::default(), None)] {
            let Action::Edit(mut command) = state.update(Message::ResetCurve) else {
                panic!("the reset is an edit");
            };
            command.apply(&mut state.roll);
            assert_eq!(state.roll.curve, roll_curve);
            assert_eq!(state.roll.frames[0].overrides.curve, frame_curve);
        }
        assert!(matches!(state.update(Message::ResetCurve), Action::None));
    }

    #[test]
    fn the_eyedropper_needs_the_negative_on_screen() {
        let (mut state, _) = State::open(roll(1), 0, HashMap::new(), Engine::default(), false);
        let _ = state.update(Message::EyedropperToggled(true));
        assert!(!state.eyedropper);
    }

    /// Applies the edit of `action` to the roll of `state`, as the app
    /// does, and returns the command for the history.
    fn apply_edit(state: &mut State, action: Action<Message>) -> Command {
        let (Action::Edit(command) | Action::Drag(command)) = action else {
            panic!("expected an edit");
        };
        let mut roll = state.roll.clone();
        command.clone().apply(&mut roll);
        let _ = state.set_roll(roll, &[0]);
        command
    }

    #[test]
    fn the_brush_size_stays_in_its_limits() {
        let (mut state, _) = State::open(
            analyzed_roll(1),
            0,
            HashMap::new(),
            Engine::default(),
            false,
        );
        let _ = state.update(Message::BrushRadiusChanged(1000.0));
        assert_eq!(state.brush_radius, BRUSH_RADIUS_RANGE.1);
        let _ = state.update(Message::BrushRadiusChanged(12.4));
        assert_eq!(state.brush_radius, 12.0);
    }

    #[test]
    fn a_brush_stroke_is_one_undo_step() {
        let (mut state, _) = State::open(
            analyzed_roll(1),
            0,
            HashMap::new(),
            Engine::default(),
            false,
        );
        let _ = state.update(rendered(request(0, Stage::After, false)));
        let _ = state.update(Message::BrushSelected(Brush::Add));
        let mut history = crate::edit::History::default();
        let mut roll = state.roll.clone();

        let stroke = [100.0, 105.0, 110.0].map(|x| Point::new(x, 50.0)).to_vec();
        let edit = state.update(Message::Painted(stroke));
        history.apply(&mut roll, apply_edit(&mut state, edit));

        assert_eq!(roll.frames[0].overrides.manual_dust.added.len(), 3);
        assert_eq!(state.dust_overlay.marks().len(), 3);
        history.undo(&mut roll);
        assert!(roll.frames[0].overrides.manual_dust.is_empty());
    }

    #[test]
    fn each_drawn_area_is_one_undo_step_and_clear_removes_all() {
        let (mut state, _) = State::open(
            analyzed_roll(1),
            0,
            HashMap::new(),
            Engine::default(),
            false,
        );
        let _ = state.update(rendered(request(0, Stage::After, false)));
        let mut history = crate::edit::History::default();
        let mut roll = state.roll.clone();
        for brush in [Brush::Include, Brush::Exclude] {
            let _ = state.update(Message::BrushSelected(brush));
            let edit = state.update(Message::AreaDrawn(
                Point::new(10.0, 10.0),
                Point::new(80.0, 60.0),
            ));
            history.apply(&mut roll, apply_edit(&mut state, edit));
        }

        let areas = &roll.frames[0].overrides.manual_dust.areas;
        assert_eq!(areas.len(), 2);
        assert_eq!(areas[1].kind, AreaKind::Exclude);
        assert_eq!(state.dust_overlay.areas().len(), 2);
        history.undo(&mut roll);
        assert_eq!(roll.frames[0].overrides.manual_dust.areas.len(), 1);

        let edit = state.update(Message::AreasCleared);
        history.apply(&mut roll, apply_edit(&mut state, edit));
        assert!(roll.frames[0].overrides.manual_dust.is_empty());
    }

    #[test]
    fn keep_drops_the_added_spots_under_it() {
        let (mut state, _) = State::open(
            analyzed_roll(1),
            0,
            HashMap::new(),
            Engine::default(),
            false,
        );
        let _ = state.update(rendered(request(0, Stage::After, false)));
        let point = Point::new(100.0, 50.0);
        for brush in [Brush::Add, Brush::Remove] {
            let _ = state.update(Message::BrushSelected(brush));
            let edit = state.update(Message::Painted(vec![point]));
            apply_edit(&mut state, edit);
        }

        let manual = &state.roll.frames[0].overrides.manual_dust;
        assert!(manual.added.is_empty());
        assert_eq!(manual.removed.len(), 1);
        // Keep removes marks and draws none.
        assert!(state.dust_overlay.marks().is_empty());
    }
    #[test]
    fn each_defect_control_is_one_undo_step_and_keeps_the_manual_spots() {
        let (mut state, _) = State::open(
            analyzed_roll(1),
            0,
            HashMap::new(),
            Engine::default(),
            false,
        );
        let _ = state.update(rendered(request(0, Stage::After, false)));
        let _ = state.update(Message::BrushSelected(Brush::Add));
        let mut history = crate::edit::History::default();
        let mut roll = state.roll.clone();
        let edit = state.update(Message::Painted(vec![Point::new(100.0, 50.0)]));
        history.apply(&mut roll, apply_edit(&mut state, edit));

        let on = DefectSettings::default();
        let mut high_hairs = on;
        high_hairs.hair.sensitivity = Sensitivity::High;
        for defects in [Some(on), Some(high_hairs), None] {
            let edit = state.update(Message::DefectsChanged(defects));
            history.apply(&mut roll, apply_edit(&mut state, edit));
            assert_eq!(roll.frames[0].overrides.defects, defects);
            assert_eq!(roll.frames[0].overrides.manual_dust.added.len(), 1);
        }
        // The same value is no edit.
        assert!(matches!(
            state.update(Message::DefectsChanged(None)),
            Action::None
        ));

        history.undo(&mut roll);
        assert_eq!(roll.frames[0].overrides.defects, Some(high_hairs));
        history.undo(&mut roll);
        assert_eq!(roll.frames[0].overrides.defects, Some(on));
        history.undo(&mut roll);
        assert_eq!(roll.frames[0].overrides.defects, None);
        assert_eq!(roll.frames[0].overrides.manual_dust.added.len(), 1);
    }

    #[test]
    fn the_detection_shows_while_its_render_runs() {
        let (mut state, _) = State::open(
            analyzed_roll(1),
            0,
            HashMap::new(),
            Engine::default(),
            false,
        );
        let running = request(0, Stage::After, false);
        let _ = state.update(Message::DetectingDefects(request(0, Stage::Before, false)));
        assert_ne!(state.loading_text().as_deref(), Some("Detecting defects…"));

        let _ = state.update(Message::DetectingDefects(running));
        assert_eq!(state.loading_text().as_deref(), Some("Detecting defects…"));
        let _ = state.update(rendered(running));
        assert_eq!(state.loading_text(), None);
    }
}
