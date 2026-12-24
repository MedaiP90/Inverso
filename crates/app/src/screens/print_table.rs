//! The dark table with paper prints of the session grid. It has no film strips,
//! so the user sees at once that the images are digital prints and not a roll.

use iced::widget::text::Wrapping;
use iced::widget::{Column, Row, center, container, image, row, stack, text};
use iced::{Center, Element, Fill, Padding, Point, Size};

use super::light_table::{
    FRAMES_PER_STRIP, PADDING, STRIP_SPACING, TILE_PADDING, note_width, scroll_area,
};
use crate::theme::{self, MONO, MUTED};

/// Prints in one row. The selection moves by the same step in all grids.
pub(super) const PRINTS_PER_ROW: usize = FRAMES_PER_STRIP;
/// White paper around the picture.
const PAPER_BORDER: f32 = 8.0;
/// Space between two prints of a row.
const PRINT_SPACING: f32 = 14.0;
/// Height of the file name below a print.
const CAPTION_HEIGHT: f32 = 24.0;
/// Height of the note below a selected print: room for the profiles and some
/// lines of adjustments. It is fixed, so the scroll knows where the note ends.
const NOTE_HEIGHT: f32 = 236.0;
/// Shape of a print without a picture.
const BLANK_PICTURE: Size = Size::new(3.0, 2.0);

/// The table with `rows` of prints. `on_scroll` gets the top offset and the
/// visible height.
pub(super) fn table<'a, M: 'a>(
    rows: impl Into<Element<'a, M>>,
    id: &'static str,
    on_scroll: fn(f32, f32) -> M,
) -> Element<'a, M> {
    // The space is in the scroll area, so its edge does not cut the shadows.
    let rows = container(rows).padding(PADDING);
    container(scroll_area(rows, id, on_scroll))
        .width(Fill)
        .height(Fill)
        .style(theme::print_table)
        .into()
}

pub(super) fn print_row<'a, M: 'a>(prints: Row<'a, M>) -> Element<'a, M> {
    prints.spacing(PRINT_SPACING).into()
}

/// The height of a row, for square places of `tile_width`: portrait and
/// landscape prints have the same size.
pub(super) fn row_height(tile_width: f32) -> f32 {
    tile_width + CAPTION_HEIGHT
}

/// The `rows` with `note` over them, if there is one. It is at the row of the
/// photo at the index `noted`.
pub(super) fn with_note<'a, M: 'a>(
    rows: Column<'a, M>,
    row_count: usize,
    noted: usize,
    tile_width: f32,
    note: impl FnOnce(Size, Point) -> Element<'a, M>,
) -> Element<'a, M> {
    let row_step = row_height(tile_width) + STRIP_SPACING;
    let row_width = PRINTS_PER_ROW as f32 * (tile_width + PRINT_SPACING) - PRINT_SPACING;
    let width = note_width(tile_width);
    let (row, column) = (noted / PRINTS_PER_ROW, noted % PRINTS_PER_ROW);
    let left = (column as f32 * (tile_width + PRINT_SPACING))
        .min(row_width - width)
        .max(0.0);
    let top = row as f32 * row_step + row_height(tile_width);
    // The stack takes the size of the rows, so the rows make room for a note
    // below the last row and for one that is wider than a short row.
    let rows_height = row_count as f32 * row_step - STRIP_SPACING;
    let below = (top + NOTE_HEIGHT - rows_height).max(0.0);
    let rows = container(rows)
        .width(row_width.max(width))
        .padding(Padding::ZERO.bottom(below));
    stack![
        rows,
        note(Size::new(width, NOTE_HEIGHT), Point::new(left, top))
    ]
    .into()
}

/// The height to show for the focused row, with the space below the last one. A
/// row `with_note` shows its note too.
pub(super) fn scroll_extent(tile_width: f32, with_note: bool) -> f32 {
    let note = if with_note { NOTE_HEIGHT } else { 0.0 };
    row_height(tile_width) + note + PADDING
}

/// One print on the table, or a blank paper without a `picture`. A `selected`
/// print has an outline.
pub(super) fn print<'a, M: 'a>(
    picture: Option<&image::Handle>,
    selected: bool,
    tile_width: f32,
) -> Element<'a, M> {
    let size = picture_size(picture, tile_width);
    let content: Element<'a, M> = match picture {
        Some(handle) => image(handle.clone()).width(Fill).height(Fill).into(),
        None => center(text("No preview").size(12).color(theme::PAPER_TEXT)).into(),
    };
    let paper = container(container(content).width(size.width).height(size.height))
        .padding(PAPER_BORDER)
        .style(theme::photo_paper);
    let outline = if selected {
        theme::selected_frame
    } else {
        container::transparent
    };
    container(container(paper).padding(TILE_PADDING).style(outline))
        .center_x(tile_width)
        .align_bottom(tile_width)
        .into()
}

/// The `file_name` below a print, between its two marks.
pub(super) fn caption<'a, M: 'a>(
    before: Option<Element<'a, M>>,
    file_name: &'a str,
    after: Option<Element<'a, M>>,
    tile_width: f32,
) -> Element<'a, M> {
    let name = text(file_name)
        .font(MONO)
        .size(11)
        .color(MUTED)
        .wrapping(Wrapping::None);
    container(row![before, name, after].spacing(6).align_y(Center))
        .center_x(tile_width)
        .center_y(CAPTION_HEIGHT)
        .clip(true)
        .into()
}

/// The largest size of `picture` that fits with its paper in a square place of
/// `tile_width`.
fn picture_size(picture: Option<&image::Handle>, tile_width: f32) -> Size {
    let size = match picture {
        Some(image::Handle::Rgba { width, height, .. }) => {
            Size::new((*width).max(1) as f32, (*height).max(1) as f32)
        }
        _ => BLANK_PICTURE,
    };
    let side = tile_width - 2.0 * (PAPER_BORDER + TILE_PADDING);
    let scale = side / size.width.max(size.height);
    Size::new(
        (size.width * scale).round().max(1.0),
        (size.height * scale).round().max(1.0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_print_keeps_the_shape_of_its_photo() {
        let size = |width, height| {
            let pixels = vec![0; (width * height * 4) as usize];
            let handle = image::Handle::from_rgba(width, height, pixels);
            picture_size(Some(&handle), 172.0)
        };
        assert_eq!(size(30, 20), Size::new(150.0, 100.0));
        assert_eq!(size(20, 30), Size::new(100.0, 150.0));
        assert_eq!(size(20, 20), Size::new(150.0, 150.0));
        assert_eq!(picture_size(None, 172.0), Size::new(150.0, 100.0));
    }
}
