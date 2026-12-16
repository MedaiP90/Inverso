//! Roll grid: thumbnails of all frames of the roll, in roll order or with
//! the frames to check first (a setting). The user selects frames for work
//! on many frames at a time.

use std::collections::BTreeSet;

use iced::animation::{Animation, Easing};
use iced::keyboard::{self, Key, Modifiers, key::Named};
use iced::time::{Duration, Instant};
use iced::widget::scrollable::AbsoluteOffset;
use iced::widget::{
    button, center, column, container, image, mouse_area, operation, row, scrollable, space, stack,
    text, tooltip,
};
use iced::{ContentFit, Element, Fill, Subscription, window};
use inverso_engine::{DetectionFlag, FrameGeometry};
use inverso_project::{DustStrength, Frame};

use super::{Action, Destination};
use crate::edit::Command;
use crate::theme::{
    self, AMBER, EDGE_PRINT, Icon, MONO, MUTED, SANS_SEMIBOLD, SPROCKET_HOLE, icon, icon_button,
    menu_item, readout, section_label,
};
use crate::widgets::sprocket_band;

/// Frames in one strip: film folders keep a 35 mm roll in strips of six.
const FRAMES_PER_STRIP: usize = 6;
/// Largest and smallest width of a tile in logical pixels. The tiles
/// shrink so that a strip of six fits in the window.
const MAX_TILE_WIDTH: f32 = 200.0;
const MIN_TILE_WIDTH: f32 = 100.0;
/// Space around the thumbnail for the selection outline.
const TILE_PADDING: f32 = 3.0;
/// Height of the sprocket bands above and below the frames.
const SPROCKET_HEIGHT: f32 = 16.0;
/// Height of the edge print with the frame numbers.
const EDGE_HEIGHT: f32 = 16.0;
/// Space between the frames of a strip.
const SPACING: f32 = 10.0;
/// Space at the ends of a strip.
const STRIP_PADDING: f32 = 12.0;
/// Space between two strips on the light table.
const STRIP_SPACING: f32 = 20.0;
const PADDING: f32 = 24.0;
/// Width that the scrollbar takes from the grid.
const SCROLLBAR_WIDTH: f32 = 12.0;
/// Width of the side panel with the focused frame.
const PANEL_WIDTH: f32 = 280.0;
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
    /// The frame has its own settings.
    edited: bool,
    /// The user turned the dust removal of this frame off.
    dust_off: bool,
}

impl Tile {
    /// Makes the tile of the frame at `index` of the roll.
    pub fn new(
        index: usize,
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
            edited: !frame.overrides.is_empty(),
            dust_off: is_dust_off(frame),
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
    /// The drop-down menu of the top bar is open.
    menu_open: bool,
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
    Keyboard(keyboard::Event),
    /// The window width changed.
    Resized(f32),
    /// The grid scrolled or changed size: top offset and visible height.
    Scrolled(f32, f32),
    /// Open or close the drop-down menu of the top bar.
    MenuToggled(bool),
    /// A new animation frame of the window.
    Tick(Instant),
    CopySettings,
    PasteSettings,
    ResetToAutomatic,
    OpenAppSettings,
}

impl State {
    /// Makes the grid of `tiles` for a window of `window_width` pixels.
    /// With `check_first`, the frames to check come first.
    pub fn new(mut tiles: Vec<Tile>, window_width: f32, check_first: bool) -> Self {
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
            menu_open: false,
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
            tile.edited = !frame.overrides.is_empty();
            tile.dust_off = is_dust_off(frame);
        }
        sort_tiles(&mut self.tiles, self.check_first);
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
        if is_menu_command(&message) {
            self.menu_open = false;
        }
        match message {
            Message::CloseRoll => return Action::CloseRoll,
            Message::Save => return Action::SaveProject,
            Message::Clicked(frame) => self.select(frame, self.modifiers),
            Message::Opened(frame) => return Action::OpenFrame(frame),
            Message::OnlyToCheckToggled(only) => self.only_to_check = only,
            Message::Resized(width) => self.tile_width = tile_width(width),
            Message::Scrolled(top, height) => self.viewport = Some((top, height)),
            Message::Keyboard(event) => return self.key(event),
            Message::MenuToggled(open) => self.menu_open = open,
            Message::Tick(now) => self.now = now,
            Message::OpenAppSettings => return Action::Navigate(Destination::Settings),
            Message::CopySettings => {
                if let Some(&frame) = self.selection.first() {
                    return Action::CopySettings(frame);
                }
            }
            Message::PasteSettings => {
                return Action::PasteSettings(self.selection.iter().copied().collect());
            }
            Message::ResetToAutomatic => {
                return Action::Edit(Command::reset(self.selection.iter().copied()));
            }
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
        if !self.menu_open {
            return screen.into();
        }
        theme::with_menu(screen, self.menu(), Message::MenuToggled(false))
    }

    fn header(&self) -> Element<'_, Message> {
        let bar = row![
            icon_button(Icon::ArrowLeft, "Close roll", Some(Message::CloseRoll)),
            space().width(Fill),
            icon_button(Icon::Save, "Save", Some(Message::Save)),
            theme::menu_button(Message::MenuToggled(!self.menu_open)),
        ]
        .spacing(10)
        .align_y(iced::Center);
        theme::top_bar(bar)
    }

    /// The filter of the grid, the settings actions of the selected frames,
    /// and the app settings.
    fn menu(&self) -> Element<'_, Message> {
        let any_selected = !self.selection.is_empty();
        let filter_icon = if self.only_to_check {
            Icon::SquareCheck
        } else {
            Icon::Square
        };
        theme::menu([
            menu_item(
                filter_icon,
                "Show only frames to check",
                Some(Message::OnlyToCheckToggled(!self.only_to_check)),
            ),
            theme::menu_separator(),
            menu_item(
                Icon::Copy,
                "Copy settings",
                (self.selection.len() == 1).then_some(Message::CopySettings),
            ),
            menu_item(
                Icon::ClipboardPaste,
                "Paste settings",
                (any_selected && self.can_paste).then_some(Message::PasteSettings),
            ),
            menu_item(
                Icon::RotateCcw,
                "Reset to automatic",
                any_selected.then_some(Message::ResetToAutomatic),
            ),
            theme::menu_separator(),
            menu_item(
                Icon::Settings,
                "App settings",
                Some(Message::OpenAppSettings),
            ),
        ])
    }

    /// The film strips on the light table: one strip for each grid row.
    fn light_table(&self) -> Element<'_, Message> {
        let content: Element<'_, Message> = if self.visible().next().is_none() {
            center(text("No frames to show")).into()
        } else {
            let mut tiles = self.visible().peekable();
            let mut strips = column![].spacing(STRIP_SPACING);
            while tiles.peek().is_some() {
                let strip: Vec<&Tile> = tiles.by_ref().take(FRAMES_PER_STRIP).collect();
                strips = strips.push(self.strip_view(&strip));
            }
            // Horizontal scroll only in a window too narrow for six small tiles.
            scrollable(strips)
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

    /// The focused frame, larger, with its state.
    fn panel(&self) -> Element<'_, Message> {
        let focused = self
            .focus
            .or_else(|| self.selection.first().copied())
            .and_then(|frame| self.tiles.iter().find(|tile| tile.index == frame));
        let content: Element<'_, Message> = match focused {
            None => text("Select a frame to see it here.")
                .size(13)
                .color(MUTED)
                .into(),
            Some(tile) => {
                let picture: Element<'_, Message> = match &tile.thumbnail {
                    Some(handle) => image(handle.clone()).width(Fill).into(),
                    None => center(text("No preview")).height(160).into(),
                };
                let settings = if tile.edited {
                    "Edited settings"
                } else {
                    "Automatic settings"
                };
                let mut details = column![
                    row![
                        text(format!("Frame {}", tile.number)).font(SANS_SEMIBOLD),
                        space().width(Fill),
                        text(format!("{}A", tile.number)).font(MONO).color(MUTED),
                    ],
                    picture,
                    section_label("Settings"),
                    text(settings).size(13),
                ]
                .spacing(12);
                if let Some(reason) = &tile.check {
                    details = details
                        .push(section_label("Check the crop"))
                        .push(text(reason).size(12));
                }
                if let Some(error) = &tile.error {
                    details = details
                        .push(section_label("Error"))
                        .push(text(error).size(12));
                }
                column![
                    scrollable(details).height(Fill),
                    button(
                        row![icon(Icon::Maximize), text("Open frame")]
                            .spacing(6)
                            .align_y(iced::Center),
                    )
                    .width(Fill)
                    .on_press(Message::Opened(tile.index)),
                ]
                .spacing(12)
                .into()
            }
        };
        container(content)
            .padding(20)
            .width(PANEL_WIDTH)
            .height(Fill)
            .into()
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
        let row = position / FRAMES_PER_STRIP;
        let strip = strip_height(self.tile_width);
        match self
            .viewport
            .and_then(|(top, height)| scroll_target(row, top, height, strip))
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
        if tile.edited {
            marks = marks.push(tooltip(
                icon(Icon::SlidersHorizontal).size(12).color(AMBER),
                container(text("Edited settings").size(12))
                    .padding(8)
                    .style(container::rounded_box),
                tooltip::Position::Bottom,
            ));
        }
        if tile.dust_off {
            marks = marks.push(tooltip(
                icon(Icon::BrushCleaning).size(12).color(AMBER),
                container(text("Dust removal off for this frame").size(12))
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
fn tile_width(window_width: f32) -> f32 {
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
fn tile_height(tile_width: f32) -> f32 {
    (tile_width * 2.0 / 3.0).round()
}

/// Width of a strip of six frames. A short last strip keeps the full
/// length, as a cut strip in a film folder does.
fn strip_width(tile_width: f32) -> f32 {
    FRAMES_PER_STRIP as f32 * (tile_width + SPACING) - SPACING + 2.0 * STRIP_PADDING
}

/// Height of a strip: the frames, the sprocket bands, and the edge print.
fn strip_height(tile_width: f32) -> f32 {
    tile_height(tile_width) + 2.0 * SPROCKET_HEIGHT + EDGE_HEIGHT
}

/// Scroll offset that shows grid `row` in a viewport at `top` with
/// `height`, for strips of `strip_height`. `None` if the row is already
/// fully visible.
fn scroll_target(row: usize, top: f32, height: f32, strip_height: f32) -> Option<f32> {
    let row_top = row as f32 * (strip_height + STRIP_SPACING);
    let row_bottom = row_top + strip_height;
    if row_top < top {
        Some(row_top)
    } else if row_bottom > top + height {
        Some(row_bottom - height)
    } else {
        None
    }
}

/// Returns `true` if the frame has its own dust strength `Off`.
fn is_dust_off(frame: &Frame) -> bool {
    frame.overrides.dust_removal == Some(DustStrength::Off)
}

/// A small label with `details` as tooltip.
fn badge<'a>(
    label: iced::widget::Text<'a>,
    details: &'a str,
    style: fn(&iced::Theme) -> container::Style,
) -> Element<'a, Message> {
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

/// A menu entry closes the menu after its action.
fn is_menu_command(message: &Message) -> bool {
    matches!(
        message,
        Message::OnlyToCheckToggled(_)
            | Message::CopySettings
            | Message::PasteSettings
            | Message::ResetToAutomatic
            | Message::OpenAppSettings
    )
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
            edited: false,
            dust_off: false,
        }
    }

    #[test]
    fn a_frame_without_its_badge_leaves_the_top_of_the_grid() {
        let mut state = State::new(vec![tile(0, false), tile(1, true)], 1000.0, true);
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
    fn grid_of(count: usize) -> State {
        let tiles = (0..count).map(|index| tile(index, index == 2 || index == 4));
        State::new(tiles.collect(), width_for(MAX_TILE_WIDTH), true)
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
        let state = State::new(vec![tile(0, false), failed], 1000.0, true);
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
        assert_eq!(scroll_target(1, 0.0, 2.0 * row, strip), None);
        assert_eq!(scroll_target(0, row, 2.0 * row, strip), Some(0.0));
        assert_eq!(
            scroll_target(3, 0.0, 2.0 * row, strip),
            Some(3.0 * row + strip - 2.0 * row)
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
        let state = State::new(tiles, width_for(MAX_TILE_WIDTH), false);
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
        let mut state = State::new(tiles, width_for(MAX_TILE_WIDTH), false);
        state.set_check_first(true);
        let order: Vec<usize> = state.tiles.iter().map(|tile| tile.index).collect();
        assert_eq!(order, [2, 0, 1, 3]);
    }

    #[test]
    fn menu_entry_and_escape_close_the_menu() {
        let mut state = grid_of(3);
        let _ = state.update(Message::MenuToggled(true));
        assert!(matches!(
            state.update(Message::OpenAppSettings),
            Action::Navigate(Destination::Settings)
        ));
        assert!(!state.menu_open);

        let _ = state.update(Message::MenuToggled(true));
        let _ = press(&mut state, Named::Escape, Modifiers::empty());
        assert!(!state.menu_open);
    }
}
