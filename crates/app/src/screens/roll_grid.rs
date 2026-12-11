//! Roll grid: thumbnails of all frames of the roll. Frames that need a check
//! come first. The user selects frames for work on many frames at a time.

use std::collections::BTreeSet;

use iced::keyboard::{self, Key, Modifiers, key::Named};
use iced::widget::scrollable::AbsoluteOffset;
use iced::widget::{
    button, center, checkbox, column, container, image, mouse_area, operation, row, scrollable,
    space, text, tooltip,
};
use iced::{Element, Fill};
use inverso_engine::{DetectionFlag, FrameGeometry};
use inverso_project::Frame;

use super::Action;
use crate::edit::Command;
use crate::theme::{Icon, icon};

/// Width of a tile in logical pixels.
const TILE_WIDTH: f32 = 200.0;
/// Height of the thumbnail area of a tile: a 3:2 frame at the tile width.
const THUMBNAIL_HEIGHT: f32 = 134.0;
/// Height of the row with the frame number and the badges.
const INFO_HEIGHT: f32 = 24.0;
const TILE_PADDING: f32 = 6.0;
/// Fixed, so that the scroll position of a grid row is known.
const TILE_HEIGHT: f32 = THUMBNAIL_HEIGHT + INFO_HEIGHT + 3.0 * TILE_PADDING;
const SPACING: f32 = 8.0;
const PADDING: f32 = 16.0;
/// Width that the scrollbar takes from the grid.
const SCROLLBAR_WIDTH: f32 = 12.0;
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
    columns: usize,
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
    CopySettings,
    PasteSettings,
    ResetToAutomatic,
}

impl State {
    /// Makes the grid of `tiles` for a window of `window_width` pixels.
    pub fn new(mut tiles: Vec<Tile>, window_width: f32) -> Self {
        sort_tiles(&mut tiles);
        Self {
            tiles,
            only_to_check: false,
            can_paste: false,
            selection: BTreeSet::new(),
            anchor: None,
            focus: None,
            modifiers: Modifiers::empty(),
            columns: columns(window_width),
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

    /// Shows the "Check" badge of the frame at `index` again after a change
    /// of `frame`. A frame that changes its badge moves to its new place.
    pub fn update_check(&mut self, index: usize, frame: &Frame) {
        if let Some(tile) = self.tiles.iter_mut().find(|tile| tile.index == index) {
            tile.check = check_reason(frame);
        }
        sort_tiles(&mut self.tiles);
    }

    /// Shows a new thumbnail of the frame at `index`.
    pub fn set_thumbnail(&mut self, index: usize, thumbnail: image::Handle) {
        if let Some(tile) = self.tiles.iter_mut().find(|tile| tile.index == index) {
            tile.thumbnail = Some(thumbnail);
        }
    }

    pub fn update(&mut self, message: Message) -> Action<Message> {
        match message {
            Message::CloseRoll => return Action::CloseRoll,
            Message::Save => return Action::SaveProject,
            Message::Clicked(frame) => self.select(frame, self.modifiers),
            Message::Opened(frame) => return Action::OpenFrame(frame),
            Message::OnlyToCheckToggled(only) => self.only_to_check = only,
            Message::Resized(width) => self.columns = columns(width),
            Message::Scrolled(top, height) => self.viewport = Some((top, height)),
            Message::Keyboard(event) => return self.key(event),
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
        let any_selected = !self.selection.is_empty();
        let header = row![
            button("Close roll").on_press(Message::CloseRoll),
            button("Save").on_press(Message::Save),
            checkbox(self.only_to_check)
                .label("Show only frames to check")
                .on_toggle(Message::OnlyToCheckToggled),
            space().width(Fill),
            button("Copy settings")
                .on_press_maybe((self.selection.len() == 1).then_some(Message::CopySettings)),
            button("Paste settings").on_press_maybe(
                (any_selected && self.can_paste).then_some(Message::PasteSettings),
            ),
            button("Reset to automatic")
                .on_press_maybe(any_selected.then_some(Message::ResetToAutomatic)),
            text(format!("{} selected", self.selection.len())),
        ]
        .spacing(12)
        .align_y(iced::Center);

        let mut tiles = self.visible().map(|tile| self.tile_view(tile)).peekable();
        let mut grid = column![].spacing(SPACING);
        while tiles.peek().is_some() {
            grid = grid.push(row(tiles.by_ref().take(self.columns)).spacing(SPACING));
        }
        let body: Element<'_, Message> = if self.visible().next().is_none() {
            center(text("No frames to show")).into()
        } else {
            scrollable(grid)
                .id(GRID_ID)
                .on_scroll(|viewport| {
                    Message::Scrolled(viewport.absolute_offset().y, viewport.bounds().height)
                })
                .width(Fill)
                .height(Fill)
                .into()
        };
        column![header, body].spacing(12).padding(PADDING).into()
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
                let columns = self.columns as isize;
                let step = match named {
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
        let row = position / self.columns;
        match self
            .viewport
            .and_then(|(top, height)| scroll_target(row, top, height))
        {
            Some(y) => Action::Run(operation::scroll_to(GRID_ID, AbsoluteOffset { x: 0.0, y })),
            None => Action::None,
        }
    }

    fn tile_view<'a>(&self, tile: &'a Tile) -> Element<'a, Message> {
        let picture: Element<'a, Message> = match &tile.thumbnail {
            Some(handle) => image(handle.clone())
                .width(Fill)
                .height(THUMBNAIL_HEIGHT)
                .into(),
            None => center(text("No preview"))
                .width(Fill)
                .height(THUMBNAIL_HEIGHT)
                .into(),
        };
        let mut info = row![text(format!("#{}", tile.number)), space().width(Fill)]
            .spacing(6)
            .height(INFO_HEIGHT)
            .align_y(iced::Center);
        if let Some(reason) = &tile.check {
            info = info.push(badge(text("Check"), reason, container::warning));
        }
        if let Some(error) = &tile.error {
            info = info.push(badge(icon(Icon::CircleAlert), error, container::danger));
        }
        let style = if self.selection.contains(&tile.index) {
            container::primary
        } else {
            container::bordered_box
        };
        mouse_area(
            container(column![picture, info].spacing(TILE_PADDING))
                .padding(TILE_PADDING)
                .width(TILE_WIDTH)
                .height(TILE_HEIGHT)
                .style(style),
        )
        .on_press(Message::Clicked(tile.index))
        .on_double_click(Message::Opened(tile.index))
        .into()
    }
}

/// Number of tile columns that fit in a window of `window_width` pixels.
fn columns(window_width: f32) -> usize {
    let width = window_width - 2.0 * PADDING - SCROLLBAR_WIDTH + SPACING;
    ((width / (TILE_WIDTH + SPACING)).floor() as usize).max(1)
}

/// Scroll offset that shows grid `row` in a viewport at `top` with
/// `height`. `None` if the row is already fully visible.
fn scroll_target(row: usize, top: f32, height: f32) -> Option<f32> {
    let row_top = row as f32 * (TILE_HEIGHT + SPACING);
    let row_bottom = row_top + TILE_HEIGHT;
    if row_top < top {
        Some(row_top)
    } else if row_bottom > top + height {
        Some(row_bottom - height)
    } else {
        None
    }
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

/// The frames that need attention come first, then by frame number.
fn sort_tiles(tiles: &mut [Tile]) {
    tiles.sort_by_key(|tile| (!tile.needs_attention(), tile.number));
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
        }
    }

    #[test]
    fn a_frame_without_its_badge_leaves_the_top_of_the_grid() {
        let mut state = State::new(vec![tile(0, false), tile(1, true)], 1000.0);
        assert_eq!(state.tiles[0].index, 1);

        // The frame has no detection now, so it has no badge.
        state.update_check(1, &Frame::new(2, "2.raf"));
        let order: Vec<usize> = state.tiles.iter().map(|tile| tile.index).collect();
        assert_eq!(order, vec![0, 1]);
    }

    /// Window width that fits exactly `columns` tiles.
    fn width_for(columns: usize) -> f32 {
        columns as f32 * (TILE_WIDTH + SPACING) + 2.0 * PADDING + SCROLLBAR_WIDTH
    }

    /// Six frames; frames 2 and 4 need a check. Two columns.
    fn grid() -> State {
        let tiles = (0..6).map(|index| tile(index, index == 2 || index == 4));
        State::new(tiles.collect(), width_for(2))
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
        let state = State::new(vec![tile(0, false), failed], 1000.0);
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
        // Display order 2, 4 | 0, 1 | 3, 5 in two columns.
        let mut state = grid();
        assert_eq!(state.columns, 2);
        let _ = press(&mut state, Named::ArrowRight, Modifiers::empty());
        assert_eq!(selected(&state), [2]);
        let _ = press(&mut state, Named::ArrowDown, Modifiers::empty());
        assert_eq!(selected(&state), [0]);
        let _ = press(&mut state, Named::ArrowRight, Modifiers::SHIFT);
        assert_eq!(selected(&state), [0, 1]);
        let _ = press(&mut state, Named::ArrowDown, Modifiers::empty());
        let _ = press(&mut state, Named::ArrowDown, Modifiers::empty());
        assert_eq!(selected(&state), [5]);
        let _ = press(&mut state, Named::ArrowUp, Modifiers::empty());
        let _ = press(&mut state, Named::ArrowUp, Modifiers::empty());
        let _ = press(&mut state, Named::ArrowUp, Modifiers::empty());
        assert_eq!(selected(&state), [4]);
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
        let row = TILE_HEIGHT + SPACING;
        let mut state = grid();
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
        let row = TILE_HEIGHT + SPACING;
        assert_eq!(scroll_target(1, 0.0, 2.0 * row), None);
        assert_eq!(scroll_target(0, row, 2.0 * row), Some(0.0));
        assert_eq!(
            scroll_target(3, 0.0, 2.0 * row),
            Some(3.0 * row + TILE_HEIGHT - 2.0 * row)
        );
    }

    #[test]
    fn columns_follow_the_window_width() {
        assert_eq!(columns(100.0), 1);
        let mut state = grid();
        let _ = state.update(Message::Resized(width_for(5)));
        assert_eq!(state.columns, 5);
    }
}
