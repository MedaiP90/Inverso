//! Roll grid: thumbnails of all frames of the roll, in roll order or with
//! the frames to check first (a setting). The user selects frames for work
//! on many frames at a time. A field note under the focused frame shows its
//! state and the actions on the selection; the side panel holds the roll
//! settings.

use std::collections::BTreeSet;
use std::path::PathBuf;

use iced::animation::{Animation, Easing};
use iced::keyboard::{self, Key, Modifiers, key::Named};
use iced::time::{Duration, Instant};
use iced::widget::scrollable::AbsoluteOffset;
use iced::widget::{
    Text, button, center, column, container, image, mouse_area, opaque, operation, row, scrollable,
    slider, space, stack, text, toggler, tooltip,
};
use iced::{ContentFit, Element, Fill, Subscription, window};
use inverso_core::ColorShift;
use inverso_engine::{DetectionFlag, FrameGeometry};
use inverso_project::{FilmFormat, FilmType, Frame, FrameOverrides, FringeRemoval, RollMetadata};

use super::metadata_form::{self, MetadataForm};
use super::{Action, Destination, Project, open_folder};
use crate::edit::{Command, Turn};
use crate::presets::Presets;
use crate::theme::{
    self, AMBER, EDGE_PRINT, Icon, LIGHT_TABLE_TEXT, MONO, MUTED, SANS_SEMIBOLD, SPROCKET_HOLE,
    icon, icon_button, icon_only_button, menu_item, readout, section_label, value_row,
    wide_icon_button,
};
use crate::widgets::sprocket_band;

/// Frames in one strip: film folders keep a 35 mm roll in strips of six.
pub(super) const FRAMES_PER_STRIP: usize = 6;
/// Largest and smallest width of a tile in logical pixels. The tiles
/// shrink so that a strip of six fits in the window.
const MAX_TILE_WIDTH: f32 = 200.0;
const MIN_TILE_WIDTH: f32 = 100.0;
/// Space around the thumbnail for the selection outline.
pub(super) const TILE_PADDING: f32 = 3.0;
/// Height of the sprocket bands above and below the frames.
pub(super) const SPROCKET_HEIGHT: f32 = 16.0;
/// Height of the edge print with the frame numbers.
pub(super) const EDGE_HEIGHT: f32 = 16.0;
/// Space between the frames of a strip.
pub(super) const SPACING: f32 = 10.0;
/// Space at the ends of a strip.
pub(super) const STRIP_PADDING: f32 = 12.0;
/// Space between two strips on the light table.
pub(super) const STRIP_SPACING: f32 = 20.0;
pub(super) const PADDING: f32 = 24.0;
/// Width that the scrollbar takes from the grid.
const SCROLLBAR_WIDTH: f32 = 12.0;
/// Width of the side panel with the roll settings.
const PANEL_WIDTH: f32 = 280.0;
/// Height of the field note under a strip. The height is fixed, so the
/// scroll to the focused frame knows where the note ends.
const NOTE_HEIGHT: f32 = 200.0;
/// Space between the bottom of the frame and its field note.
const NOTE_GAP: f32 = 6.0;
/// Smallest width of the field note: room for its buttons.
const NOTE_MIN_WIDTH: f32 = 340.0;
/// Width of the metadata dialog.
const METADATA_DIALOG_WIDTH: f32 = 560.0;
/// Step of the color fringe sliders: 1%.
const FRINGE_STEP: f32 = 0.01;
const GRID_ID: &str = "roll-grid";

/// One frame in the grid.
#[derive(Debug, Clone)]
pub struct Tile {
    /// Index of the frame in the roll.
    index: usize,
    number: u32,
    /// Shared with the thumbnail cache, so the image is not uploaded again.
    thumbnail: Option<image::Handle>,
    /// Why the user must check the crop; `None` if no check is necessary.
    check: Option<String>,
    /// Error text of a frame that failed in the analysis.
    error: Option<String>,
    /// The manual edits of the frame, one line each; empty if the frame
    /// has only automatic settings.
    edits: Vec<String>,
    /// File name of the scan of the frame.
    file_name: String,
}

impl Tile {
    /// Makes the tile of the frame at `index` of a roll of `film`.
    pub fn new(
        index: usize,
        film: FilmType,
        frame: &Frame,
        thumbnail: Option<image::Handle>,
        error: Option<String>,
    ) -> Self {
        Self {
            index,
            number: frame.number,
            thumbnail,
            check: check_reason(frame),
            error,
            edits: edit_list(&frame.overrides, film),
            file_name: frame
                .source
                .file_name()
                .unwrap_or(frame.source.as_os_str())
                .to_string_lossy()
                .into_owned(),
        }
    }

    /// A failed frame also needs the attention of the user.
    fn needs_attention(&self) -> bool {
        self.check.is_some() || self.error.is_some()
    }
}

/// State of the roll grid.
#[derive(Debug)]
pub struct State {
    /// Tiles in display order: frames to check first, then by frame number.
    tiles: Vec<Tile>,
    only_to_check: bool,
    /// Copied settings exist, so "Paste settings" can work.
    can_paste: bool,
    /// Indices of the selected frames.
    selection: BTreeSet<usize>,
    /// Start of a Shift range: the last frame selected without Shift.
    anchor: Option<usize>,
    /// The frame that the arrow keys move from and that Enter opens.
    focus: Option<usize>,
    /// Modifier keys that are pressed now. A mouse click has no modifiers.
    modifiers: Modifiers,
    /// Width of a tile for the window width.
    tile_width: f32,
    /// The frames to check come before the other frames.
    check_first: bool,
    /// Name of the roll, for the top bar.
    name: String,
    /// The project file, for "Open folder".
    file: PathBuf,
    /// The drop-down menu of the top bar is open.
    menu_open: bool,
    film: FilmType,
    format: FilmFormat,
    /// Copy of the color fringe removal of the roll, for the side panel.
    fringe_removal: Option<FringeRemoval>,
    /// The app measures the lens, so the fringe switch is disabled.
    measuring_lens: bool,
    /// Copy of the roll metadata, for the side panel.
    metadata: RollMetadata,
    /// The metadata dialog with its texts; `None` while it is closed.
    metadata_form: Option<MetadataForm>,
    /// Copy of the preset library, for the suggestions of the dialog.
    presets: Presets,
    /// The light table switches on when the grid opens: the panel and the
    /// frames fade in from black.
    light: Animation<bool>,
    /// Time of the last animation frame.
    now: Instant,
    /// Top offset and height of the visible part of the grid. `None` while
    /// the whole grid fits in the window.
    viewport: Option<(f32, f32)>,
}

#[derive(Debug, Clone)]
pub enum Message {
    CloseRoll,
    Save,
    /// Click on the tile of a frame index.
    Clicked(usize),
    /// Double click on the tile of a frame index.
    Opened(usize),
    OnlyToCheckToggled(bool),
    /// Clears the selection, which closes the field note.
    ClearSelection,
    Keyboard(keyboard::Event),
    /// The window width changed.
    Resized(f32),
    /// The grid scrolled or changed size: top offset and visible height.
    Scrolled(f32, f32),
    /// A new animation frame of the window.
    Tick(Instant),
    CopySettings,
    PasteSettings,
    ResetToAutomatic,
    /// Changes the orientation of the selected frames.
    Orient(Turn),
    /// Flips all frames of the roll horizontally, also the hidden ones.
    FlipRoll,
    /// Turns the color fringe removal of the roll on or off.
    FringeRemovalToggled(bool),
    /// The "Purple fringing" slider moved to this strength.
    FringeAmountChanged(f32),
    /// The "Color shift" slider moved to this part of the measured shift.
    ShiftAmountChanged(f32),
    /// The user released a color fringe slider.
    FringeSliderReleased,
    /// Opens or closes the drop-down menu of the top bar.
    MenuToggled(bool),
    /// Opens the folder of the roll in the file manager.
    OpenFolder,
    OpenAppSettings,
    /// Opens the export dialog.
    Export,
    /// Opens the metadata dialog.
    EditMetadata,
    Metadata(metadata_form::Message),
    SaveMetadata,
    CloseMetadata,
}

impl State {
    /// Makes the grid of `tiles` for a window of `window_width` pixels.
    /// With `check_first`, the frames to check come first. The name and
    /// the roll settings come from `project`.
    pub fn new(
        mut tiles: Vec<Tile>,
        window_width: f32,
        check_first: bool,
        project: &Project,
    ) -> Self {
        sort_tiles(&mut tiles, check_first);
        let now = Instant::now();
        Self {
            tiles,
            only_to_check: false,
            can_paste: false,
            selection: BTreeSet::new(),
            anchor: None,
            focus: None,
            modifiers: Modifiers::empty(),
            tile_width: tile_width(window_width),
            check_first,
            name: project.name(),
            file: project.file.clone(),
            menu_open: false,
            film: project.roll.film,
            format: project.roll.format,
            fringe_removal: project.roll.fringe_removal,
            measuring_lens: false,
            metadata: project.roll.metadata.clone(),
            metadata_form: None,
            presets: Presets::default(),
            light: switch_on(now),
            now,
            viewport: None,
        }
    }

    /// Indices of the selected frames.
    pub fn selection(&self) -> &BTreeSet<usize> {
        &self.selection
    }

    /// The "Paste settings" button can be on.
    pub fn can_paste(&self) -> bool {
        self.can_paste
    }

    /// Turns the "Paste settings" button on or off.
    pub fn set_can_paste(&mut self, can_paste: bool) {
        self.can_paste = can_paste;
    }

    /// Shows the "Check" badge and the edit mark of the frame at `index`
    /// again after a change of `frame`. With the frames to check first, a
    /// frame that changes its badge moves to its new place.
    pub fn update_check(&mut self, index: usize, frame: &Frame) {
        if let Some(tile) = self.tiles.iter_mut().find(|tile| tile.index == index) {
            tile.check = check_reason(frame);
            tile.edits = edit_list(&frame.overrides, self.film);
        }
        sort_tiles(&mut self.tiles, self.check_first);
    }

    /// Shows `metadata` in the side panel after a change of the roll.
    pub fn set_metadata(&mut self, metadata: &RollMetadata) {
        self.metadata.clone_from(metadata);
    }

    /// Shows the color fringe removal of the roll in the side panel.
    pub fn set_fringe_removal(&mut self, value: Option<FringeRemoval>) {
        self.fringe_removal = value;
    }

    /// The color fringe removal that the side panel shows.
    pub fn fringe_removal(&self) -> Option<FringeRemoval> {
        self.fringe_removal
    }

    /// The app measures the lens for the fringe switch.
    pub fn is_measuring_lens(&self) -> bool {
        self.measuring_lens
    }

    /// Turns the fringe switch on again after the measurement of the lens.
    pub fn end_lens_measurement(&mut self) {
        self.measuring_lens = false;
    }

    /// A B&W print has no color, so its roll has no fringe switch.
    fn has_fringe_switch(&self) -> bool {
        !self.film.is_gray()
    }

    /// Takes the preset library that the metadata dialog suggests.
    pub fn set_presets(&mut self, presets: &Presets) {
        self.presets.clone_from(presets);
    }

    /// The metadata dialog is open.
    pub fn is_editing_metadata(&self) -> bool {
        self.metadata_form.is_some()
    }

    /// Animation frames while the light table switches on.
    pub fn subscription(&self) -> Subscription<Message> {
        if self.is_switching_on() {
            window::frames().map(Message::Tick)
        } else {
            Subscription::none()
        }
    }

    fn is_switching_on(&self) -> bool {
        self.light.is_animating(self.now)
    }

    /// The light of the table now: 0.0 (off) to 1.0 (on).
    fn light(&self) -> f32 {
        self.light.interpolate(0.0, 1.0, self.now)
    }

    /// Puts the frames to check first, or back in the roll order.
    pub fn set_check_first(&mut self, check_first: bool) {
        self.check_first = check_first;
        sort_tiles(&mut self.tiles, check_first);
    }

    /// Shows a new thumbnail of the frame at `index`.
    pub fn set_thumbnail(&mut self, index: usize, thumbnail: image::Handle) {
        if let Some(tile) = self.tiles.iter_mut().find(|tile| tile.index == index) {
            tile.thumbnail = Some(thumbnail);
        }
    }

    pub fn update(&mut self, message: Message) -> Action<Message> {
        match message {
            Message::CloseRoll => return Action::CloseDocument,
            Message::Save => return Action::SaveProject,
            Message::Clicked(frame) => {
                self.select(frame, self.modifiers);
                return self.scroll_to_focus();
            }
            Message::Opened(frame) => return Action::OpenFrame(frame),
            Message::OnlyToCheckToggled(only) => self.only_to_check = only,
            Message::ClearSelection => {
                self.selection.clear();
                self.anchor = None;
            }
            Message::Resized(width) => self.tile_width = tile_width(width),
            Message::Scrolled(top, height) => self.viewport = Some((top, height)),
            Message::Keyboard(event) => return self.key(event),
            Message::Tick(now) => self.now = now,
            Message::MenuToggled(open) => self.menu_open = open,
            Message::OpenFolder => {
                self.menu_open = false;
                open_folder(&self.file);
            }
            Message::OpenAppSettings => {
                self.menu_open = false;
                return Action::Navigate(Destination::Settings);
            }
            Message::CopySettings => {
                if let Some(&frame) = self.selection.first() {
                    return Action::CopySettings(frame);
                }
            }
            Message::PasteSettings => {
                return Action::PasteSettings(self.selection.iter().copied().collect());
            }
            Message::ResetToAutomatic => {
                return Action::ResetFrames(self.selection.iter().copied().collect());
            }
            Message::Orient(turn) => {
                return Action::Orient(self.selection.iter().copied().collect(), turn);
            }
            Message::FlipRoll => {
                let frames = self.tiles.iter().map(|tile| tile.index).collect();
                return Action::Orient(frames, Turn::FlipHorizontally);
            }
            Message::FringeRemovalToggled(enabled) => {
                return match self.fringe_removal {
                    Some(setting) => Action::SetFringeRemoval(FringeRemoval { enabled, ..setting }),
                    None => {
                        self.measuring_lens = true;
                        Action::MeasureLens
                    }
                };
            }
            Message::FringeAmountChanged(fringe_amount) => {
                if let Some(setting) = self.fringe_removal {
                    return Action::DragFringeRemoval(FringeRemoval {
                        fringe_amount,
                        ..setting
                    });
                }
            }
            Message::ShiftAmountChanged(shift_amount) => {
                // An iced slider has no disabled state, so it still sends its moves.
                if let Some(setting) = self.fringe_removal.filter(has_color_shift) {
                    return Action::DragFringeRemoval(FringeRemoval {
                        shift_amount,
                        ..setting
                    });
                }
            }
            Message::FringeSliderReleased => return Action::DragEnd,
            Message::Export => return Action::Navigate(Destination::Export),
            Message::EditMetadata => {
                let mut form = MetadataForm::new(&self.metadata);
                form.set_presets(&self.presets);
                self.metadata_form = Some(form);
            }
            Message::Metadata(message) => {
                if let Some(form) = &mut self.metadata_form {
                    form.update(message);
                }
            }
            Message::SaveMetadata => {
                let metadata = self.metadata_form.as_ref().and_then(MetadataForm::metadata);
                if let Some(metadata) = metadata {
                    self.metadata_form = None;
                    if metadata != self.metadata {
                        return Action::Edit(Command::set_metadata(metadata));
                    }
                }
            }
            Message::CloseMetadata => self.metadata_form = None,
        }
        Action::None
    }

    pub fn view(&self) -> Element<'_, Message> {
        let body = row![
            self.light_table(),
            container(space())
                .width(1)
                .height(Fill)
                .style(theme::divider),
            self.panel(),
        ]
        .height(Fill);
        let screen = column![self.header(), body, self.status_bar()];
        if let Some(form) = &self.metadata_form {
            return theme::modal(
                screen.into(),
                metadata_dialog(form),
                Some(Message::CloseMetadata),
            );
        }
        if !self.menu_open {
            return screen.into();
        }
        let menu = theme::menu([
            menu_item(Icon::FolderOpen, "Open folder", Some(Message::OpenFolder)),
            menu_item(
                Icon::Settings,
                "App settings",
                Some(Message::OpenAppSettings),
            ),
        ]);
        theme::with_menu(screen, menu, Message::MenuToggled(false))
    }

    fn header(&self) -> Element<'_, Message> {
        let bar = row![
            icon_button(Icon::ArrowLeft, "Close roll", Some(Message::CloseRoll)),
            space().width(Fill),
            text(&self.name).font(SANS_SEMIBOLD),
            space().width(Fill),
            icon_button(Icon::Save, "Save", Some(Message::Save)),
            icon_button(Icon::Download, "Export", Some(Message::Export)),
            theme::menu_button(Message::MenuToggled(!self.menu_open)),
        ]
        .spacing(10)
        .align_y(iced::Center);
        theme::top_bar(bar)
    }

    /// The film strips on the light table: one strip for each grid row.
    fn light_table(&self) -> Element<'_, Message> {
        let content: Element<'_, Message> = if self.visible().next().is_none() {
            center(text("No frames to show")).into()
        } else {
            let mut tiles = self.visible().peekable();
            let mut strips = column![].spacing(STRIP_SPACING);
            let mut rows = 0;
            while tiles.peek().is_some() {
                let strip: Vec<&Tile> = tiles.by_ref().take(FRAMES_PER_STRIP).collect();
                strips = strips.push(self.strip_view(&strip));
                rows += 1;
            }
            let table: Element<'_, Message> = match self.noted() {
                Some((position, tile)) => {
                    let row = position / FRAMES_PER_STRIP;
                    let top = row_top(row, self.tile_width) + note_top(self.tile_width);
                    // The stack takes the size of the strips, so a note under
                    // the last strip needs room below it.
                    let below = (top + NOTE_HEIGHT - grid_height(rows, self.tile_width)).max(0.0);
                    let note = self.note_view(tile, position % FRAMES_PER_STRIP, top);
                    stack![strips.padding(iced::Padding::ZERO.bottom(below)), note].into()
                }
                None => strips.into(),
            };
            // Horizontal scroll only in a window too narrow for six small tiles.
            scrollable(table)
                .direction(scrollable::Direction::Both {
                    vertical: scrollable::Scrollbar::default(),
                    horizontal: scrollable::Scrollbar::default(),
                })
                .id(GRID_ID)
                .on_scroll(|viewport| {
                    Message::Scrolled(viewport.absolute_offset().y, viewport.bounds().height)
                })
                .width(Fill)
                .height(Fill)
                .into()
        };
        container(content)
            .padding(PADDING)
            .width(Fill)
            .height(Fill)
            .style(theme::light_table(self.light()))
            .into()
    }

    /// One strip: sprocket bands around the frames, and the frame numbers
    /// as edge print below them.
    fn strip_view<'a>(&self, tiles: &[&'a Tile]) -> Element<'a, Message> {
        let frames = row(tiles.iter().map(|tile| self.tile_view(tile))).spacing(SPACING);
        let numbers = row(tiles.iter().map(|tile| {
            text(format!("▸ {0}    {0}A", tile.number))
                .font(MONO)
                .size(11)
                .color(theme::lit(EDGE_PRINT, self.light()))
                .width(self.tile_width)
                .center()
                .into()
        }))
        .spacing(SPACING)
        .height(EDGE_HEIGHT);
        let width = strip_width(self.tile_width);
        let hole = theme::lit(SPROCKET_HOLE, self.light());
        container(column![
            sprocket_band(SPROCKET_HEIGHT, hole),
            container(frames).padding([0.0, STRIP_PADDING]),
            sprocket_band(SPROCKET_HEIGHT, hole),
            container(numbers).padding([0.0, STRIP_PADDING]),
        ])
        .width(width)
        .height(strip_height(self.tile_width))
        .style(theme::film_strip)
        .into()
    }

    /// The field note of `tile` at column `column`, `top` pixels from the
    /// top of the grid: the state of the frame and the actions on the
    /// selected frames. It lies over the strips below, which do not move.
    fn note_view<'a>(&self, tile: &'a Tile, column: usize, top: f32) -> Element<'a, Message> {
        let ink = |label: Text<'a>| label.color(LIGHT_TABLE_TEXT);
        let mut details = column![ink(text(&tile.file_name).font(MONO).size(12))]
            .spacing(6)
            .width(Fill);
        if tile.edits.is_empty() {
            details = details.push(ink(text("Automatic settings").size(12)));
        } else {
            let chips = tile.edits.iter().map(|edit| {
                container(ink(text(edit).size(12)))
                    .padding([2, 8])
                    .style(theme::note_chip)
                    .into()
            });
            details = details
                .push(ink(text("Manual edits").font(SANS_SEMIBOLD).size(12)))
                .push(row(chips).spacing(4).wrap().vertical_spacing(4));
        }
        if let Some(reason) = &tile.check {
            details = details
                .push(ink(text("Check the crop").font(SANS_SEMIBOLD).size(12)))
                .push(ink(text(reason).size(12)));
        }
        if let Some(error) = &tile.error {
            details = details
                .push(ink(text("Error").font(SANS_SEMIBOLD).size(12)))
                .push(ink(text(error).size(12)));
        }
        let selected = self.selection.len();
        let frames = if selected == 1 {
            "this frame".to_owned()
        } else {
            format!("the {selected} selected frames")
        };
        let header = row![
            ink(text(format!("Frame {}", tile.number)).font(SANS_SEMIBOLD)),
            ink(text(format!("{}A", tile.number)).font(MONO).size(12)),
            space().width(Fill),
            button(ink(icon(Icon::X)))
                .style(button::text)
                .on_press(Message::ClearSelection),
        ]
        .spacing(8)
        .align_y(iced::Center);
        let actions = row![
            button(
                row![icon(Icon::Maximize), text("Open frame")]
                    .spacing(6)
                    .align_y(iced::Center),
            )
            .on_press(Message::Opened(tile.index)),
            space().width(Fill),
            icon_only_button(
                Icon::Copy,
                "Copy settings",
                (selected == 1).then_some(Message::CopySettings),
            ),
            icon_only_button(
                Icon::ClipboardPaste,
                format!("Paste settings to {frames}"),
                self.can_paste.then_some(Message::PasteSettings),
            ),
            icon_only_button(
                Icon::RotateCcw,
                format!("Reset {frames} to automatic"),
                Some(Message::ResetToAutomatic),
            ),
        ]
        .spacing(6)
        .align_y(iced::Center);
        let width = note_width(self.tile_width);
        let offset = (STRIP_PADDING + column as f32 * (self.tile_width + SPACING))
            .min(strip_width(self.tile_width) - width)
            .max(0.0);
        let note = container(
            column![
                header,
                scrollable(details).width(Fill).height(Fill),
                actions
            ]
            .spacing(8),
        )
        .padding([10, 14])
        .width(width)
        .height(NOTE_HEIGHT)
        .style(theme::field_note);
        // Opaque: a click on the note must not select the frame under it.
        container(opaque(note))
            .padding(iced::Padding::ZERO.left(offset).top(top))
            .into()
    }

    /// The film and format of the roll, the filter of the grid, and the
    /// settings of the whole roll.
    fn panel(&self) -> Element<'_, Message> {
        let value = |label, value: String| {
            row![
                text(label).size(13).color(MUTED),
                space().width(Fill),
                text(value).font(MONO).size(13),
            ]
        };
        let content = column![
            section_label("Roll"),
            value("Film type", self.film.to_string()),
            value("Format", self.format.to_string()),
            wide_icon_button(
                // The icon shows the axis of the flip, as in the frame view.
                Icon::FlipVertical2,
                "Flip all horizontally",
                Some(Message::FlipRoll),
            ),
            self.fringe_controls(),
            theme::rule(),
            section_label("Grid"),
            toggler(self.only_to_check)
                .label("Show only frames to check")
                .on_toggle(Message::OnlyToCheckToggled),
            theme::rule(),
            section_label("Metadata"),
            self.metadata_summary(),
            wide_icon_button(Icon::Pencil, "Edit metadata", Some(Message::EditMetadata)),
        ]
        .spacing(12);
        container(scrollable(content))
            .padding(20)
            .width(PANEL_WIDTH)
            .height(Fill)
            .into()
    }

    /// The switch of the color fringe removal and, while it is on, its two
    /// sliders. `None` for a B&W roll.
    fn fringe_controls(&self) -> Option<Element<'_, Message>> {
        if !self.has_fringe_switch() {
            return None;
        }
        let active = self.fringe_removal.filter(|setting| setting.enabled);
        let label = if self.measuring_lens {
            "Measuring the lens…"
        } else {
            "Remove color fringes"
        };
        let switch = toggler(active.is_some())
            .label(label)
            .on_toggle_maybe((!self.measuring_lens).then_some(Message::FringeRemovalToggled));
        let sliders = active.map(|setting| {
            let shift_style = if has_color_shift(&setting) {
                slider::default
            } else {
                theme::disabled_slider
            };
            column![
                fringe_slider(
                    "Purple fringing",
                    FringeRemoval::MAX_FRINGE_AMOUNT,
                    setting.fringe_amount,
                    Message::FringeAmountChanged,
                    slider::default,
                ),
                fringe_slider(
                    "Color shift",
                    FringeRemoval::MAX_SHIFT_AMOUNT,
                    setting.shift_amount,
                    Message::ShiftAmountChanged,
                    shift_style,
                ),
            ]
            .spacing(12)
        });
        Some(column![switch, sliders].spacing(12).into())
    }

    /// The set metadata values, one line each.
    fn metadata_summary(&self) -> Element<'_, Message> {
        let metadata = &self.metadata;
        let join = |parts: &[&str]| {
            parts
                .iter()
                .filter(|part| !part.is_empty())
                .copied()
                .collect::<Vec<_>>()
                .join(" ")
        };
        let iso = metadata
            .iso
            .map(|iso| format!("ISO {iso}"))
            .unwrap_or_default();
        let date = metadata
            .capture_date
            .map(|date| date.to_string())
            .unwrap_or_default();
        let lines = [
            (
                "Camera",
                join(&[&metadata.camera_make, &metadata.camera_model]),
            ),
            ("Lens", join(&[&metadata.lens_make, &metadata.lens_model])),
            ("Film", join(&[&metadata.film_stock, &iso])),
            ("Lab", metadata.lab.clone()),
            ("Author", metadata.author.clone()),
            ("Captured", date),
            (
                "Scanning device",
                metadata.scanning_device.clone().unwrap_or_default(),
            ),
        ];
        let set: Vec<Element<'_, Message>> = lines
            .into_iter()
            .filter(|(_, value)| !value.is_empty())
            .map(|(label, value)| {
                row![
                    text(label).size(13).color(MUTED),
                    space().width(Fill),
                    text(value).font(MONO).size(13),
                ]
                .spacing(8)
                .into()
            })
            .collect();
        if set.is_empty() {
            return text("No metadata yet").size(13).color(MUTED).into();
        }
        column(set).spacing(12).into()
    }

    fn status_bar(&self) -> Element<'_, Message> {
        let to_check = self
            .tiles
            .iter()
            .filter(|tile| tile.needs_attention())
            .count();
        let bar = row![
            readout(self.tiles.len().to_string(), 18.0),
            text("frames").size(12).color(MUTED),
            space().width(Fill),
            text(format!(
                "{}{to_check} to check · {} selected",
                if self.only_to_check {
                    "Showing only frames to check · "
                } else {
                    ""
                },
                self.selection.len()
            ))
            .size(12)
            .color(MUTED),
        ]
        .spacing(8)
        .align_y(iced::Center);
        container(bar)
            .padding([6, 16])
            .width(Fill)
            .style(theme::chrome)
            .into()
    }

    /// The tile that gets the field note, with its position among the
    /// visible tiles: the focused frame, while it is selected and visible.
    fn noted(&self) -> Option<(usize, &Tile)> {
        let focus = self.focus.filter(|frame| self.selection.contains(frame))?;
        self.visible()
            .enumerate()
            .find(|(_, tile)| tile.index == focus)
    }

    fn visible(&self) -> impl Iterator<Item = &Tile> {
        self.tiles
            .iter()
            .filter(|tile| !self.only_to_check || tile.needs_attention())
    }

    /// Frame indices of the visible tiles, in display order.
    fn visible_frames(&self) -> Vec<usize> {
        self.visible().map(|tile| tile.index).collect()
    }

    /// Selects `frame` as a click with `modifiers` does: one frame, a
    /// toggle with Ctrl (Cmd on macOS), or a range from the anchor with Shift.
    fn select(&mut self, frame: usize, modifiers: Modifiers) {
        self.focus = Some(frame);
        if modifiers.shift()
            && let Some(range) = self.anchor.and_then(|anchor| self.range(anchor, frame))
        {
            self.selection = range;
            return;
        }
        if modifiers.command() {
            if !self.selection.remove(&frame) {
                self.selection.insert(frame);
            }
        } else {
            self.selection = BTreeSet::from([frame]);
        }
        self.anchor = Some(frame);
    }

    /// The visible frames from `from` to `to` in display order. `None` if
    /// one of them is hidden.
    fn range(&self, from: usize, to: usize) -> Option<BTreeSet<usize>> {
        let frames = self.visible_frames();
        let start = frames.iter().position(|&frame| frame == from)?;
        let end = frames.iter().position(|&frame| frame == to)?;
        Some(
            frames[start.min(end)..=start.max(end)]
                .iter()
                .copied()
                .collect(),
        )
    }

    fn key(&mut self, event: keyboard::Event) -> Action<Message> {
        if self.is_editing_metadata() {
            let escape = matches!(
                event,
                keyboard::Event::KeyPressed {
                    key: Key::Named(Named::Escape),
                    ..
                }
            );
            return if escape {
                self.update(Message::CloseMetadata)
            } else {
                Action::None
            };
        }
        match event {
            keyboard::Event::ModifiersChanged(modifiers) => self.modifiers = modifiers,
            keyboard::Event::KeyPressed {
                key: Key::Named(named),
                modifiers,
                ..
            } => {
                let columns = FRAMES_PER_STRIP as isize;
                let step = match named {
                    Named::Escape if self.menu_open => {
                        return self.update(Message::MenuToggled(false));
                    }
                    Named::Escape => return self.update(Message::ClearSelection),
                    Named::Enter => {
                        return match self.focus {
                            Some(frame) => self.update(Message::Opened(frame)),
                            None => Action::None,
                        };
                    }
                    Named::ArrowLeft => -1,
                    Named::ArrowRight => 1,
                    Named::ArrowUp => -columns,
                    Named::ArrowDown => columns,
                    _ => return Action::None,
                };
                return self.move_focus(step, modifiers);
            }
            _ => {}
        }
        Action::None
    }

    /// Moves the focus by `step` tiles, selects the new frame, and scrolls
    /// it into view. Shift extends the range; Ctrl has no effect on the
    /// arrow keys.
    fn move_focus(&mut self, step: isize, modifiers: Modifiers) -> Action<Message> {
        let frames = self.visible_frames();
        let Some(last) = frames.len().checked_sub(1) else {
            return Action::None;
        };
        let position = self
            .focus
            .and_then(|focus| frames.iter().position(|&frame| frame == focus))
            .map_or(0, |position| {
                // A move out of the grid keeps the focus.
                position
                    .checked_add_signed(step)
                    .filter(|&next| next <= last)
                    .unwrap_or(position)
            });
        self.select(frames[position], modifiers & Modifiers::SHIFT);
        self.scroll_to_focus()
    }

    /// Scrolls the strip of the focused frame, with its field note, into
    /// view.
    fn scroll_to_focus(&self) -> Action<Message> {
        let Some(position) = self
            .focus
            .and_then(|focus| self.visible().position(|tile| tile.index == focus))
        else {
            return Action::None;
        };
        let row = position / FRAMES_PER_STRIP;
        let strip = strip_height(self.tile_width);
        let extent = if self.noted().is_some() {
            strip.max(note_top(self.tile_width) + NOTE_HEIGHT)
        } else {
            strip
        };
        match self
            .viewport
            .and_then(|(top, height)| scroll_target(row, top, height, strip, extent))
        {
            Some(y) => Action::Run(operation::scroll_to(GRID_ID, AbsoluteOffset { x: 0.0, y })),
            None => Action::None,
        }
    }

    fn tile_view<'a>(&self, tile: &'a Tile) -> Element<'a, Message> {
        let picture: Element<'a, Message> = match &tile.thumbnail {
            Some(handle) => image(handle.clone())
                .width(Fill)
                .height(Fill)
                .content_fit(ContentFit::Cover)
                .opacity(self.light())
                .into(),
            None => {
                center(text("No preview").color(theme::lit(SPROCKET_HOLE, self.light()))).into()
            }
        };
        let mut marks = row![].spacing(4);
        if !tile.edits.is_empty() {
            marks = marks.push(tooltip(
                icon(Icon::SlidersHorizontal).size(12).color(AMBER),
                container(text("Edited settings").size(12))
                    .padding(8)
                    .style(container::rounded_box),
                tooltip::Position::Bottom,
            ));
        }
        marks = marks.push(space().width(Fill));
        if let Some(reason) = &tile.check {
            marks = marks.push(badge(text("Check"), reason, container::warning));
        }
        if let Some(error) = &tile.error {
            marks = marks.push(badge(icon(Icon::CircleAlert), error, container::danger));
        }
        let style = if self.selection.contains(&tile.index) {
            theme::selected_frame
        } else {
            container::transparent
        };
        mouse_area(
            container(stack![picture, container(marks).padding(6)])
                .padding(TILE_PADDING)
                .width(self.tile_width)
                .height(tile_height(self.tile_width))
                .style(style),
        )
        .on_press(Message::Clicked(tile.index))
        .on_double_click(Message::Opened(tile.index))
        .into()
    }
}

/// Width of a tile so that a strip of six frames fits in a window of
/// `window_width` pixels, in the limits of the tile width.
pub(super) fn tile_width(window_width: f32) -> f32 {
    let available = window_width
        - PANEL_WIDTH
        - 1.0
        - 2.0 * PADDING
        - SCROLLBAR_WIDTH
        - 2.0 * STRIP_PADDING
        - (FRAMES_PER_STRIP - 1) as f32 * SPACING;
    (available / FRAMES_PER_STRIP as f32).clamp(MIN_TILE_WIDTH, MAX_TILE_WIDTH)
}

/// Height of a tile: a 3:2 frame at the tile width.
pub(super) fn tile_height(tile_width: f32) -> f32 {
    (tile_width * 2.0 / 3.0).round()
}

/// Width of a strip of six frames. A short last strip keeps the full
/// length, as a cut strip in a film folder does.
pub(super) fn strip_width(tile_width: f32) -> f32 {
    FRAMES_PER_STRIP as f32 * (tile_width + SPACING) - SPACING + 2.0 * STRIP_PADDING
}

/// Height of a strip: the frames, the sprocket bands, and the edge print.
pub(super) fn strip_height(tile_width: f32) -> f32 {
    tile_height(tile_width) + 2.0 * SPROCKET_HEIGHT + EDGE_HEIGHT
}

/// Width of the field note: two tiles, and at least room for its buttons.
fn note_width(tile_width: f32) -> f32 {
    (2.0 * tile_width + SPACING).max(NOTE_MIN_WIDTH)
}

/// Top of grid `row` for tiles of `tile_width`.
fn row_top(row: usize, tile_width: f32) -> f32 {
    row as f32 * (strip_height(tile_width) + STRIP_SPACING)
}

/// Top of the field note below the top of its row: a few pixels under the
/// frame, over the lower sprocket band.
fn note_top(tile_width: f32) -> f32 {
    SPROCKET_HEIGHT + tile_height(tile_width) + NOTE_GAP
}

/// Height of a grid of `rows` strips for tiles of `tile_width`.
fn grid_height(rows: usize, tile_width: f32) -> f32 {
    (row_top(rows, tile_width) - STRIP_SPACING).max(0.0)
}

/// Scroll offset that shows grid `row` in a viewport at `top` with
/// `height`, for strips of `strip_height`. `extent` is the height to show
/// from the top of the row: the strip, or down to the end of its field
/// note. The top of the row wins if both do not fit. `None` if the row is
/// already fully visible.
fn scroll_target(row: usize, top: f32, height: f32, strip_height: f32, extent: f32) -> Option<f32> {
    let row_top = row as f32 * (strip_height + STRIP_SPACING);
    let row_bottom = row_top + extent;
    if row_top < top {
        Some(row_top)
    } else if row_bottom > top + height {
        Some((row_bottom - height).min(row_top))
    } else {
        None
    }
}

/// The manual edits in `overrides` of a frame of a roll of `film`, one
/// line each, in the order of the frame view panel.
fn edit_list(overrides: &FrameOverrides, film: FilmType) -> Vec<String> {
    let slide = film == FilmType::E6;
    let mut edits = Vec::new();
    if overrides.crop.is_some() {
        edits.push("Crop".to_owned());
    }
    if let Some(rotation) = overrides.rotation {
        edits.push(format!("Rotation {rotation:+.1}°"));
    }
    if overrides.orientation.is_some() || overrides.mirror {
        edits.push("Orientation".to_owned());
    }
    if overrides.film_base.is_some() {
        edits.push(if slide { "Black point" } else { "Film base" }.to_owned());
    }
    if overrides.end_points.is_some() {
        edits.push(
            if slide {
                "Black and white points"
            } else {
                "End points"
            }
            .to_owned(),
        );
    }
    if let Some(exposure) = overrides.exposure {
        edits.push(format!("Exposure {exposure:+.2} EV"));
    }
    if overrides.temperature.is_some() || overrides.tint.is_some() {
        edits.push("White balance".to_owned());
    }
    if let Some(on) = overrides.gray_world {
        edits.push(format!("Gray world {}", if on { "on" } else { "off" }));
    }
    if overrides.curve.is_some() {
        edits.push("Tone curve".to_owned());
    }
    if overrides.defects.is_some() {
        edits.push("Defect detection on".to_owned());
    }
    let manual = &overrides.manual_dust;
    if !manual.added.is_empty() {
        edits.push(format!(
            "Dust spots repaired by hand: {}",
            manual.added.len()
        ));
    }
    if !manual.removed.is_empty() {
        edits.push(format!("Dust spots kept by hand: {}", manual.removed.len()));
    }
    if !manual.areas.is_empty() {
        edits.push(format!("Detection areas: {}", manual.areas.len()));
    }
    edits
}

/// The measurement found a color shift that the "Color shift" slider can
/// scale.
fn has_color_shift(setting: &FringeRemoval) -> bool {
    setting.shift != ColorShift::default()
}

/// A slider from 0% to `max` of an amount of the color fringe removal, with
/// its label and its value.
fn fringe_slider<'a>(
    label: &'a str,
    max: f32,
    amount: f32,
    on_change: fn(f32) -> Message,
    style: fn(&iced::Theme, slider::Status) -> slider::Style,
) -> Element<'a, Message> {
    column![
        value_row(label, format!("{:.0}%", amount * 100.0)),
        slider(0.0..=max, amount, on_change)
            .step(FRINGE_STEP)
            .on_release(Message::FringeSliderReleased)
            .style(style),
    ]
    .spacing(2)
    .into()
}

/// A small label with `details` as tooltip.
pub(super) fn badge<'a, M: 'a>(
    label: Text<'a>,
    details: &'a str,
    style: fn(&iced::Theme) -> container::Style,
) -> Element<'a, M> {
    tooltip(
        container(label.size(12)).padding([2, 6]).style(style),
        container(text(details).size(12))
            .padding(8)
            .max_width(360)
            .style(container::rounded_box),
        tooltip::Position::Bottom,
    )
    .into()
}

/// Time for the light table to switch on.
const SWITCH_ON: Duration = Duration::from_millis(1200);

/// The light table animation from off to on, started at `now`.
fn switch_on(now: Instant) -> Animation<bool> {
    Animation::new(false)
        .duration(SWITCH_ON)
        .easing(Easing::EaseInOut)
        .go(true, now)
}

/// Sorts the tiles by frame number. With `check_first`, the frames that
/// need attention come before the others.
fn sort_tiles(tiles: &mut [Tile], check_first: bool) {
    tiles.sort_by_key(|tile| (check_first && !tile.needs_attention(), tile.number));
}

/// Why the user must check the crop of `frame` ("Check" badge); `None` if
/// no check is necessary or the user accepted the crop.
pub fn check_reason(frame: &Frame) -> Option<String> {
    frame
        .geometry
        .as_ref()
        .filter(|geometry| geometry.needs_check() && !frame.reviewed)
        .map(geometry_reason)
}

/// The detection flags and the confidence factors, one item on each line.
fn geometry_reason(geometry: &FrameGeometry) -> String {
    let factors = &geometry.confidence_factors;
    let mut lines: Vec<String> = geometry.flags.iter().map(flag_text).collect();
    lines.push(format!(
        "Confidence {:.2}: edge strength {:.2}, edge coverage {:.2}, aspect ratio {:.2}, \
         parallel sides {:.2}, holder-limited {:.2}, weak sides {:.2}",
        geometry.confidence,
        factors.edge_strength,
        factors.edge_coverage,
        factors.aspect_ratio,
        factors.parallel_sides,
        factors.holder_limited,
        factors.weak_sides,
    ));
    lines.join("\n")
}

fn flag_text(flag: &DetectionFlag) -> String {
    match flag {
        DetectionFlag::WeakEdge(side) => format!("{side:?} edge is weak"),
        DetectionFlag::HolderLimitsSide(side) => format!("{side:?} edge is the holder edge"),
        DetectionFlag::AspectRatioMismatch => {
            "Crop does not have the aspect ratio of the format".to_owned()
        }
        DetectionFlag::FarFromRollMedian => "Roll median replaced the frame values".to_owned(),
        DetectionFlag::SidesNotParallel => "Opposite edges are not parallel".to_owned(),
    }
}

/// The metadata dialog: the form, and Cancel and Save. Save is off while
/// a field is not valid.
fn metadata_dialog(form: &MetadataForm) -> Element<'_, Message> {
    let footer = row![
        text("All frames of the roll get this metadata.")
            .size(12)
            .color(MUTED),
        space().width(Fill),
        button(text("Cancel")).on_press(Message::CloseMetadata),
        icon_button(
            Icon::Save,
            "Save",
            form.metadata().is_some().then_some(Message::SaveMetadata),
        ),
    ]
    .spacing(8)
    .align_y(iced::Center);
    theme::dialog(
        Icon::Pencil,
        "Roll metadata",
        METADATA_DIALOG_WIDTH,
        form.view().map(Message::Metadata),
        footer,
    )
}

#[cfg(test)]
mod tests {
    use iced::keyboard::{Location, key::Physical};

    use super::*;

    /// Tile of frame `index` with number `index + 1`.
    fn tile(index: usize, check: bool) -> Tile {
        Tile {
            index,
            number: index as u32 + 1,
            thumbnail: None,
            check: check.then(|| "check".to_owned()),
            error: None,
            edits: Vec::new(),
            file_name: format!("scan-{index}.raf"),
        }
    }

    #[test]
    fn a_frame_without_its_badge_leaves_the_top_of_the_grid() {
        let mut state = State::new(
            vec![tile(0, false), tile(1, true)],
            1000.0,
            true,
            &project(),
        );
        assert_eq!(state.tiles[0].index, 1);

        // The frame has no detection now, so it has no badge.
        state.update_check(1, &Frame::new(2, "2.raf"));
        let order: Vec<usize> = state.tiles.iter().map(|tile| tile.index).collect();
        assert_eq!(order, vec![0, 1]);
    }

    /// Window width that gives tiles of `tile_width`.
    fn width_for(tile_width: f32) -> f32 {
        FRAMES_PER_STRIP as f32 * (tile_width + SPACING) - SPACING
            + PANEL_WIDTH
            + 1.0
            + 2.0 * PADDING
            + SCROLLBAR_WIDTH
            + 2.0 * STRIP_PADDING
    }

    /// `count` frames; frames 2 and 4 need a check and come first.
    fn project() -> Project {
        Project {
            roll: inverso_project::Roll::new(FilmType::C41, FilmFormat::Mm35, Vec::new()),
            file: std::path::PathBuf::from("/rolls/Trieste/roll.inverso.toml"),
        }
    }

    #[test]
    fn the_grid_shows_the_roll_name() {
        assert_eq!(grid_of(1).name, "Trieste");
    }

    fn grid_of(count: usize) -> State {
        let tiles = (0..count).map(|index| tile(index, index == 2 || index == 4));
        State::new(tiles.collect(), width_for(MAX_TILE_WIDTH), true, &project())
    }

    /// Six frames: one strip.
    fn grid() -> State {
        grid_of(6)
    }

    fn click(state: &mut State, frame: usize, modifiers: Modifiers) {
        let _ = state.update(Message::Keyboard(keyboard::Event::ModifiersChanged(
            modifiers,
        )));
        let _ = state.update(Message::Clicked(frame));
    }

    fn press(state: &mut State, key: Named, modifiers: Modifiers) -> Action<Message> {
        state.update(Message::Keyboard(keyboard::Event::KeyPressed {
            key: Key::Named(key),
            modified_key: Key::Named(key),
            physical_key: Physical::Unidentified(keyboard::key::NativeCode::Unidentified),
            location: Location::Standard,
            modifiers,
            text: None,
            repeat: false,
        }))
    }

    fn type_metadata(state: &mut State, field: metadata_form::Field, value: &str) {
        let _ = state.update(Message::Metadata(metadata_form::Message::Typed(
            field,
            value.to_owned(),
        )));
    }

    #[test]
    fn saved_metadata_becomes_an_edit() {
        let mut state = grid();
        let _ = state.update(Message::EditMetadata);
        type_metadata(&mut state, metadata_form::Field::Lab, "Local lab");

        let Action::Edit(command) = state.update(Message::SaveMetadata) else {
            panic!("Save must send an edit");
        };

        let mut roll = project().roll;
        command.clone().apply(&mut roll);
        assert_eq!(roll.metadata.lab, "Local lab");
        assert!(!state.is_editing_metadata());
    }

    #[test]
    fn only_color_film_has_the_fringe_switch() {
        for (film, expected) in [
            (FilmType::C41, true),
            (FilmType::E6, true),
            (FilmType::Bw, false),
        ] {
            let mut project = project();
            project.roll.film = film;
            let state = State::new(Vec::new(), 1000.0, false, &project);
            assert_eq!(state.fringe_controls().is_some(), expected, "{film}");
        }
    }

    #[test]
    fn the_color_shift_slider_needs_a_measured_shift() {
        let mut state = grid();
        state.set_fringe_removal(Some(FringeRemoval::new(ColorShift::default())));

        let shift = state.update(Message::ShiftAmountChanged(0.5));
        let fringe = state.update(Message::FringeAmountChanged(0.5));

        assert!(matches!(shift, Action::None));
        assert!(matches!(fringe, Action::DragFringeRemoval(_)));
    }

    #[test]
    fn invalid_metadata_keeps_the_dialog_open() {
        let mut state = grid();
        let _ = state.update(Message::EditMetadata);
        type_metadata(&mut state, metadata_form::Field::Iso, "0");

        assert!(matches!(state.update(Message::SaveMetadata), Action::None));
        assert!(state.is_editing_metadata());
    }

    #[test]
    fn keys_close_only_the_metadata_dialog() {
        let mut state = grid();
        click(&mut state, 1, Modifiers::empty());
        let _ = state.update(Message::EditMetadata);

        let _ = press(&mut state, Named::ArrowRight, Modifiers::empty());
        let _ = press(&mut state, Named::Escape, Modifiers::empty());

        assert!(!state.is_editing_metadata());
        assert_eq!(selected(&state), vec![1]);
    }

    fn selected(state: &State) -> Vec<usize> {
        state.selection().iter().copied().collect()
    }

    #[test]
    fn frames_to_check_come_first_then_by_number() {
        let order: Vec<usize> = grid().tiles.iter().map(|tile| tile.index).collect();
        assert_eq!(order, [2, 4, 0, 1, 3, 5]);
    }

    #[test]
    fn failed_frames_come_first() {
        let mut failed = tile(3, false);
        failed.error = Some("cannot decode".to_owned());
        let state = State::new(vec![tile(0, false), failed], 1000.0, true, &project());
        assert_eq!(state.tiles[0].index, 3);
    }

    #[test]
    fn click_selects_one_frame() {
        let mut state = grid();
        click(&mut state, 1, Modifiers::empty());
        click(&mut state, 3, Modifiers::empty());
        assert_eq!(selected(&state), [3]);
    }

    #[test]
    fn command_click_toggles_a_frame() {
        let mut state = grid();
        click(&mut state, 1, Modifiers::empty());
        click(&mut state, 3, Modifiers::COMMAND);
        assert_eq!(selected(&state), [1, 3]);
        click(&mut state, 1, Modifiers::COMMAND);
        assert_eq!(selected(&state), [3]);
    }

    #[test]
    fn shift_click_selects_a_range_in_display_order() {
        let mut state = grid();
        click(&mut state, 4, Modifiers::empty());
        click(&mut state, 1, Modifiers::SHIFT);
        assert_eq!(selected(&state), [0, 1, 4]);
        // The anchor stays, so a second Shift click changes the range.
        click(&mut state, 2, Modifiers::SHIFT);
        assert_eq!(selected(&state), [2, 4]);
    }

    #[test]
    fn shift_click_without_anchor_selects_one_frame() {
        let mut state = grid();
        click(&mut state, 3, Modifiers::SHIFT);
        assert_eq!(selected(&state), [3]);
    }

    #[test]
    fn range_uses_only_visible_frames() {
        let mut state = grid();
        let _ = state.update(Message::OnlyToCheckToggled(true));
        assert_eq!(state.visible_frames(), [2, 4]);
        click(&mut state, 2, Modifiers::empty());
        click(&mut state, 4, Modifiers::SHIFT);
        assert_eq!(selected(&state), [2, 4]);
    }

    #[test]
    fn arrow_keys_move_the_selection_in_the_grid() {
        // Display order 2, 4, 0, 1, 3, 5 | 6 to 11 | 12 in strips of six.
        let mut state = grid_of(13);
        let _ = press(&mut state, Named::ArrowRight, Modifiers::empty());
        assert_eq!(selected(&state), [2]);
        let _ = press(&mut state, Named::ArrowDown, Modifiers::empty());
        assert_eq!(selected(&state), [6]);
        let _ = press(&mut state, Named::ArrowRight, Modifiers::SHIFT);
        assert_eq!(selected(&state), [6, 7]);
        let _ = press(&mut state, Named::ArrowUp, Modifiers::empty());
        assert_eq!(selected(&state), [4]);
        // A move out of the grid keeps the focus.
        let _ = press(&mut state, Named::ArrowDown, Modifiers::empty());
        let _ = press(&mut state, Named::ArrowDown, Modifiers::empty());
        assert_eq!(selected(&state), [7]);
    }

    #[test]
    fn enter_opens_the_focused_frame() {
        let mut state = grid();
        assert!(matches!(
            press(&mut state, Named::Enter, Modifiers::empty()),
            Action::None
        ));
        click(&mut state, 1, Modifiers::empty());
        assert!(matches!(
            press(&mut state, Named::Enter, Modifiers::empty()),
            Action::OpenFrame(1)
        ));
    }

    #[test]
    fn arrow_keys_scroll_the_focused_row_into_view() {
        let row = strip_height(MAX_TILE_WIDTH) + STRIP_SPACING;
        let mut state = grid_of(13);
        // No viewport: the grid fits in the window.
        assert!(matches!(
            press(&mut state, Named::ArrowDown, Modifiers::empty()),
            Action::None
        ));
        let _ = state.update(Message::Scrolled(0.0, row));
        // The focus moves from row 0 to row 1, below the viewport.
        assert!(matches!(
            press(&mut state, Named::ArrowDown, Modifiers::empty()),
            Action::Run(_)
        ));
    }

    #[test]
    fn scroll_target_shows_the_whole_row() {
        let strip = strip_height(MAX_TILE_WIDTH);
        let row = strip + STRIP_SPACING;
        assert_eq!(scroll_target(1, 0.0, 2.0 * row, strip, strip), None);
        assert_eq!(scroll_target(0, row, 2.0 * row, strip, strip), Some(0.0));
        assert_eq!(
            scroll_target(3, 0.0, 2.0 * row, strip, strip),
            Some(3.0 * row + strip - 2.0 * row)
        );
        // The note of the row also comes into view.
        assert_eq!(
            scroll_target(1, 0.0, 2.0 * row, strip, strip + NOTE_HEIGHT),
            Some(row + strip + NOTE_HEIGHT - 2.0 * row)
        );
        // In a short viewport, the top of the row wins.
        assert_eq!(
            scroll_target(1, 0.0, strip, strip, strip + NOTE_HEIGHT),
            Some(row)
        );
    }

    #[test]
    fn strips_of_six_frames_fit_the_window_width() {
        assert_eq!(tile_width(width_for(150.0)), 150.0);
        assert_eq!(tile_width(10_000.0), MAX_TILE_WIDTH);
        assert_eq!(tile_width(400.0), MIN_TILE_WIDTH);
        let mut state = grid();
        let _ = state.update(Message::Resized(width_for(120.0)));
        assert_eq!(state.tile_width, 120.0);
        assert_eq!(tile_height(120.0), 80.0);
    }

    #[test]
    fn frames_keep_the_roll_order_by_default() {
        let tiles = (0..4).map(|index| tile(index, index == 2)).collect();
        let state = State::new(tiles, width_for(MAX_TILE_WIDTH), false, &project());
        let order: Vec<usize> = state.tiles.iter().map(|tile| tile.index).collect();
        assert_eq!(order, [0, 1, 2, 3]);
    }

    #[test]
    fn light_table_switches_on_after_opening() {
        let mut state = grid_of(3);
        assert!(state.light() < 0.01);
        assert!(state.is_switching_on());
        let _ = state.update(Message::Tick(state.now + SWITCH_ON));
        assert!((state.light() - 1.0).abs() < 1e-6);
        assert!(!state.is_switching_on());
    }

    #[test]
    fn changed_setting_sorts_the_open_grid_again() {
        let tiles = (0..4).map(|index| tile(index, index == 2)).collect();
        let mut state = State::new(tiles, width_for(MAX_TILE_WIDTH), false, &project());
        state.set_check_first(true);
        let order: Vec<usize> = state.tiles.iter().map(|tile| tile.index).collect();
        assert_eq!(order, [2, 0, 1, 3]);
    }

    #[test]
    fn the_edit_list_names_each_manual_edit() {
        assert!(edit_list(&FrameOverrides::default(), FilmType::C41).is_empty());
        let mut overrides = FrameOverrides {
            exposure: Some(0.3),
            tint: Some(0.1),
            curve: Some(Default::default()),
            ..FrameOverrides::default()
        };
        let spot = inverso_project::DustSpot {
            x: 0.5,
            y: 0.5,
            radius: 0.01,
        };
        overrides.manual_dust.added = vec![spot; 2];
        overrides.defects = Some(Default::default());
        assert_eq!(
            edit_list(&overrides, FilmType::C41),
            [
                "Exposure +0.30 EV",
                "White balance",
                "Tone curve",
                "Defect detection on",
                "Dust spots repaired by hand: 2",
            ]
        );
    }

    #[test]
    fn the_note_shows_under_the_focused_selected_frame() {
        let mut state = grid_of(3);
        assert!(state.noted().is_none());
        click(&mut state, 1, Modifiers::empty());
        assert_eq!(state.noted().map(|(_, tile)| tile.index), Some(1));
        // Ctrl-click takes the frame out of the selection: no note.
        click(&mut state, 1, Modifiers::COMMAND);
        assert!(state.noted().is_none());
    }

    #[test]
    fn escape_closes_the_menu_before_the_note() {
        let mut state = grid_of(3);
        click(&mut state, 0, Modifiers::empty());
        let _ = state.update(Message::MenuToggled(true));
        let _ = press(&mut state, Named::Escape, Modifiers::empty());
        assert!(!state.menu_open);
        assert_eq!(selected(&state), vec![0]);
    }

    #[test]
    fn escape_clears_the_selection_and_closes_the_note() {
        let mut state = grid_of(3);
        click(&mut state, 0, Modifiers::empty());
        let _ = press(&mut state, Named::Escape, Modifiers::empty());
        assert!(selected(&state).is_empty());
        assert!(state.noted().is_none());
    }

    #[test]
    fn the_settings_button_opens_the_app_settings() {
        let mut state = grid_of(3);
        assert!(matches!(
            state.update(Message::OpenAppSettings),
            Action::Navigate(Destination::Settings)
        ));
    }
}
