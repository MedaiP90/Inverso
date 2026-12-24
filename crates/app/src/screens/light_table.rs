//! The light table with film strips of the roll grid. The session grid shares
//! its measures, its marks, and the scroll to a row.

use iced::widget::scrollable::AbsoluteOffset;
use iced::widget::{Row, Text, column, container, opaque, operation, scrollable, text, tooltip};
use iced::{Element, Fill, Padding, Point, Size};

use super::Action;
use crate::theme::{self, AMBER, Icon, SPROCKET_HOLE, icon};
use crate::widgets::sprocket_band;

/// Frames in one strip: film folders keep a 35 mm roll in strips of six.
pub(super) const FRAMES_PER_STRIP: usize = 6;
/// Largest and smallest width of a tile in logical pixels. The tiles
/// shrink so that a strip of six fits in the window.
pub(super) const MAX_TILE_WIDTH: f32 = 200.0;
pub(super) const MIN_TILE_WIDTH: f32 = 100.0;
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
pub(super) const SCROLLBAR_WIDTH: f32 = 12.0;
/// Width of the side panel with the settings.
pub(super) const PANEL_WIDTH: f32 = 280.0;

/// Smallest width of the field note: room for its buttons.
const NOTE_MIN_WIDTH: f32 = 340.0;

/// Top offset and height of the visible part of a grid.
pub(super) type Viewport = (f32, f32);

/// The scroll area of `strips`. `on_scroll` gets the top offset and the visible
/// height.
pub(super) fn scroll_area<'a, M: 'a>(
    strips: impl Into<Element<'a, M>>,
    id: &'static str,
    on_scroll: fn(f32, f32) -> M,
) -> Element<'a, M> {
    // Horizontal scroll only in a window too narrow for six small tiles.
    scrollable(strips)
        .direction(scrollable::Direction::Both {
            vertical: scrollable::Scrollbar::default(),
            horizontal: scrollable::Scrollbar::default(),
        })
        .id(id)
        .on_scroll(move |viewport| {
            on_scroll(viewport.absolute_offset().y, viewport.bounds().height)
        })
        .width(Fill)
        .height(Fill)
        .into()
}

/// The lit table around `content`, with a `light` from 0.0 (off) to 1.0 (on).
pub(super) fn table<'a, M: 'a>(content: Element<'a, M>, light: f32) -> Element<'a, M> {
    container(content)
        .padding(PADDING)
        .width(Fill)
        .height(Fill)
        .style(theme::light_table(light))
        .into()
}

/// One strip: sprocket bands around the `tiles`, and one text below each tile
/// as edge print.
pub(super) fn strip<'a, M: 'a>(
    tiles: Row<'a, M>,
    edge_print: Row<'a, M>,
    tile_width: f32,
    light: f32,
) -> Element<'a, M> {
    let hole = theme::lit(SPROCKET_HOLE, light);
    container(column![
        sprocket_band(SPROCKET_HEIGHT, hole),
        container(tiles.spacing(SPACING)).padding([0.0, STRIP_PADDING]),
        sprocket_band(SPROCKET_HEIGHT, hole),
        container(edge_print.spacing(SPACING).height(EDGE_HEIGHT)).padding([0.0, STRIP_PADDING]),
    ])
    .width(strip_width(tile_width))
    .height(strip_height(tile_width))
    .style(theme::film_strip)
    .into()
}

/// The place of one image in a strip, with an outline if it is `selected`.
pub(super) fn tile<'a, M: 'a>(
    content: impl Into<Element<'a, M>>,
    selected: bool,
    tile_width: f32,
) -> Element<'a, M> {
    let style = if selected {
        theme::selected_frame
    } else {
        container::transparent
    };
    container(content)
        .padding(TILE_PADDING)
        .width(tile_width)
        .height(tile_height(tile_width))
        .style(style)
        .into()
}

/// A paper note with its top left corner at `position` in the grid. It lies over
/// the rows below, which do not move. Long `details` scroll.
pub(super) fn field_note<'a, M: 'a>(
    header: impl Into<Element<'a, M>>,
    details: impl Into<Element<'a, M>>,
    actions: impl Into<Element<'a, M>>,
    size: Size,
    position: Point,
) -> Element<'a, M> {
    let details = scrollable(details).width(Fill).height(Fill);
    let note = container(column![header.into(), details, actions.into()].spacing(8))
        .padding([10, 14])
        .width(size.width)
        .height(size.height)
        .style(theme::field_note);
    // Opaque: a click on the note must not select the image under it.
    container(opaque(note))
        .padding(Padding::ZERO.left(position.x).top(position.y))
        .into()
}

/// Width of the field note: two tiles, and at least room for its buttons.
pub(super) fn note_width(tile_width: f32) -> f32 {
    (2.0 * tile_width + SPACING).max(NOTE_MIN_WIDTH)
}

/// One value on a field note.
pub(super) fn chip<'a, M: 'a>(content: impl Into<Element<'a, M>>) -> Element<'a, M> {
    container(content)
        .padding([2, 8])
        .style(theme::note_chip)
        .into()
}

/// The mark on an image that has its own settings.
pub(super) fn edited_mark<'a, M: 'a>() -> Element<'a, M> {
    tooltip(
        icon(Icon::SlidersHorizontal).size(12).color(AMBER),
        container(text("Edited settings").size(12))
            .padding(8)
            .style(container::rounded_box),
        tooltip::Position::Bottom,
    )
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

/// Scrolls the grid `id` so that `row` is visible, down to `extent` pixels from
/// its top. All rows have `row_height`. `viewport` is `None` while the whole grid
/// fits in the window.
pub(super) fn scroll_to_row<M: Send + 'static>(
    id: &'static str,
    row: usize,
    viewport: Option<Viewport>,
    row_height: f32,
    extent: f32,
) -> Action<M> {
    match viewport.and_then(|(top, height)| scroll_target(row, top, height, row_height, extent)) {
        Some(y) => Action::Run(operation::scroll_to(id, AbsoluteOffset { x: 0.0, y })),
        None => Action::None,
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

/// Top of grid `row` for tiles of `tile_width`.
pub(super) fn row_top(row: usize, tile_width: f32) -> f32 {
    row as f32 * (strip_height(tile_width) + STRIP_SPACING)
}

/// Height of a grid of `rows` strips for tiles of `tile_width`.
pub(super) fn grid_height(rows: usize, tile_width: f32) -> f32 {
    (row_top(rows, tile_width) - STRIP_SPACING).max(0.0)
}

/// Scroll offset that shows grid `row` in a viewport at `top` with
/// `height`, for strips of `strip_height`. `extent` is the height to show
/// from the top of the row: the strip, or down to the end of its field
/// note. The top of the row wins if both do not fit. `None` if the row is
/// already fully visible.
pub(super) fn scroll_target(
    row: usize,
    top: f32,
    height: f32,
    strip_height: f32,
    extent: f32,
) -> Option<f32> {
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
