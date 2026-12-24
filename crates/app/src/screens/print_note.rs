//! The field note of a photo in the session grid: the film, the paper, and the
//! adjustments that make its print. A photo can differ from the session in each
//! of them, so the values of the photo itself have a mark.

use iced::widget::{button, column, container, row, space, text};
use iced::{Center, Element, Fill, Padding, Point, Size};
use inverso_project::{PhotoGeometry, PrintSession, SessionPhoto};

use super::light_table::{chip, field_note};
use super::print_controls::{self, Applied, Values};
use crate::theme::{self, Icon, LIGHT_TABLE_TEXT, MONO, SANS_SEMIBOLD, icon, with_tip};

/// Width of the labels "Film" and "Paper".
const LABEL_WIDTH: f32 = 44.0;
/// Space at the right of the values, so the scroll bar does not cover them.
const SCROLLBAR_SPACE: f32 = 14.0;

/// The note of `photo` with its corner at `position` on the table. `error` tells
/// why the photo did not load.
pub(super) fn view<'a, M: Clone + 'a>(
    session: &PrintSession,
    photo: &'a SessionPhoto,
    error: Option<&'a str>,
    (size, position): (Size, Point),
    on_open: M,
    on_close: M,
) -> Element<'a, M> {
    let file_name = photo.path.file_name().unwrap_or_default().to_string_lossy();
    let header = row![
        text(file_name).font(MONO).size(13).width(Fill),
        button(icon(Icon::X).color(LIGHT_TABLE_TEXT))
            .style(button::text)
            .on_press(on_close),
    ]
    .align_y(Center);

    let settings = session.effective_settings(photo).print;
    let values = Values::Photo {
        settings: &settings,
        own: &photo.overrides,
    };
    let profiles = print_controls::profiles(values).into_iter();
    let profiles = profiles.map(|(label, profile)| {
        row![
            text(label).font(SANS_SEMIBOLD).size(12).width(LABEL_WIDTH),
            text(profile.text).size(12),
            profile.is_own.then(own_mark),
        ]
        .spacing(6)
        .align_y(Center)
        .into()
    });
    let adjustments = print_controls::adjustments(values).into_iter();
    let chips = adjustments
        .chain(geometry_edits(&photo.geometry))
        .map(|applied| {
            let label = text(applied.text).size(12);
            chip(
                row![applied.is_own.then(own_mark), label]
                    .spacing(4)
                    .align_y(Center),
            )
        });
    let error = error.map(|error| {
        column![
            text("Error").font(SANS_SEMIBOLD).size(12),
            text(error).size(12)
        ]
    });
    let details = column![
        error,
        column(profiles).spacing(2),
        row(chips).spacing(4).wrap().vertical_spacing(4),
    ]
    .spacing(8)
    .padding(Padding::ZERO.right(SCROLLBAR_SPACE))
    .width(Fill);

    let has_own = !photo.overrides.is_empty();
    let legend = has_own.then(|| {
        row![own_mark(), text("only this photo").size(11)]
            .spacing(4)
            .align_y(Center)
    });
    let actions = row![
        theme::icon_button(Icon::Maximize, "Open photo", Some(on_open)),
        space().width(Fill),
        legend,
    ]
    .align_y(Center);
    field_note(header, details, actions, size, position)
}

/// The mark of a value that belongs to the photo and not to the session.
fn own_mark<'a, M: 'a>() -> Element<'a, M> {
    let mark = icon(Icon::SlidersHorizontal)
        .size(12)
        .color(theme::NOTE_MARK);
    with_tip(container(mark), "This photo has its own value")
}

/// The geometry always belongs to the photo, so it needs no mark.
fn geometry_edits(geometry: &PhotoGeometry) -> Vec<Applied> {
    let crop = geometry.crop.map(|_| "Crop".to_owned());
    let rotation =
        (geometry.rotation != 0.0).then(|| format!("Rotation {:+.2}°", geometry.rotation));
    let is_turned = geometry.mirror || geometry.orientation != PhotoGeometry::default().orientation;
    let orientation = is_turned.then(|| "Orientation".to_owned());
    [crop, rotation, orientation]
        .into_iter()
        .flatten()
        .map(|text| Applied {
            text,
            is_own: false,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_note_lists_only_the_changed_geometry() {
        let texts = |geometry| {
            let edits = geometry_edits(&geometry).into_iter();
            edits.map(|edit| edit.text).collect::<Vec<_>>()
        };
        assert!(texts(PhotoGeometry::default()).is_empty());
        let turned = PhotoGeometry {
            rotation: -1.5,
            mirror: true,
            ..PhotoGeometry::default()
        };
        assert_eq!(texts(turned), ["Rotation -1.50°", "Orientation"]);
    }
}
