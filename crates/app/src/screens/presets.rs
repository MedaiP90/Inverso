//! "Manage presets" dialog: edits and deletes the entries of the preset
//! library. It opens from the app settings dialog and changes the library
//! of the app state directly; the app saves the file when it closes.

use iced::widget::{Column, button, column, container, row, scrollable, text, text_input};
use iced::{Center, Element, Fill};

use crate::presets::{Equipment, Film, Presets};
use crate::theme::{self, Icon, MONO, MUTED, icon, icon_button, section_label};

/// Width of the dialog.
const WIDTH: f32 = 600.0;
/// Highest height of the lists before they scroll.
const MAX_BODY_HEIGHT: f32 = 460.0;
/// Width of the ISO fields.
const ISO_WIDTH: f32 = 80.0;

/// One list of the library.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum List {
    Cameras,
    Lenses,
    Films,
    Labs,
}

/// One text of one entry, at its index in its list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Entry {
    CameraMake(usize),
    CameraModel(usize),
    LensMake(usize),
    LensModel(usize),
    FilmName(usize),
    FilmIso(usize),
    Lab(usize),
}

#[derive(Debug, Clone)]
pub enum Message {
    Edited(Entry, String),
    Deleted(List, usize),
    /// Adds an empty entry at the end of the list, for the user to fill.
    Added(List),
    /// Back to the app settings dialog.
    Close,
}

/// Applies an edit or a delete to `presets`. An ISO text that is not a
/// positive whole number is ignored, and an empty one removes the ISO.
pub fn update(message: Message, presets: &mut Presets) {
    match message {
        Message::Edited(entry, value) => edit(presets, entry, value),
        Message::Deleted(list, index) => delete(presets, list, index),
        Message::Added(list) => add(presets, list),
        Message::Close => {}
    }
}

fn edit(presets: &mut Presets, entry: Entry, value: String) {
    let target = match entry {
        Entry::CameraMake(index) => presets.cameras.get_mut(index).map(|item| &mut item.make),
        Entry::CameraModel(index) => presets.cameras.get_mut(index).map(|item| &mut item.model),
        Entry::LensMake(index) => presets.lenses.get_mut(index).map(|item| &mut item.make),
        Entry::LensModel(index) => presets.lenses.get_mut(index).map(|item| &mut item.model),
        Entry::FilmName(index) => presets.films.get_mut(index).map(|film| &mut film.name),
        Entry::Lab(index) => presets.labs.get_mut(index),
        Entry::FilmIso(index) => {
            let Some(film) = presets.films.get_mut(index) else {
                return;
            };
            let value = value.trim();
            if value.is_empty() {
                film.iso = None;
            } else if let Ok(iso) = value.parse() {
                film.iso = Some(iso);
            }
            return;
        }
    };
    if let Some(target) = target {
        *target = value;
    }
}

fn delete(presets: &mut Presets, list: List, index: usize) {
    match list {
        List::Cameras => remove_at(&mut presets.cameras, index),
        List::Lenses => remove_at(&mut presets.lenses, index),
        List::Films => remove_at(&mut presets.films, index),
        List::Labs => remove_at(&mut presets.labs, index),
    }
}

fn add(presets: &mut Presets, list: List) {
    match list {
        List::Cameras => presets.cameras.push(Equipment::default()),
        List::Lenses => presets.lenses.push(Equipment::default()),
        List::Films => presets.films.push(Film::default()),
        List::Labs => presets.labs.push(String::new()),
    }
}

fn remove_at<T>(items: &mut Vec<T>, index: usize) {
    if index < items.len() {
        items.remove(index);
    }
}

/// The dialog for `presets`.
pub fn view(presets: &Presets) -> Element<'_, Message> {
    let films = presets.films.iter().enumerate().map(|(index, film)| {
        let iso = film.iso.map(|iso| iso.to_string()).unwrap_or_default();
        entry_row(
            [
                field("Name", &film.name, Entry::FilmName(index)),
                container(
                    text_input("ISO", &iso)
                        .on_input(move |value| Message::Edited(Entry::FilmIso(index), value))
                        .font(MONO),
                )
                .width(ISO_WIDTH)
                .into(),
            ],
            List::Films,
            index,
        )
    });
    let labs =
        presets.labs.iter().enumerate().map(|(index, lab)| {
            entry_row([field("Name", lab, Entry::Lab(index))], List::Labs, index)
        });
    let lists = column![
        section(
            "Cameras",
            List::Cameras,
            equipment(
                &presets.cameras,
                List::Cameras,
                Entry::CameraMake,
                Entry::CameraModel
            )
        ),
        section(
            "Lenses",
            List::Lenses,
            equipment(
                &presets.lenses,
                List::Lenses,
                Entry::LensMake,
                Entry::LensModel
            )
        ),
        section("Films", List::Films, films.collect()),
        section("Labs", List::Labs, labs.collect()),
    ]
    .spacing(14)
    .padding(iced::Padding::ZERO.bottom(12).right(12));
    let body = container(scrollable(lists)).max_height(MAX_BODY_HEIGHT);

    let footer = row![
        text("Saved roll metadata adds new entries.")
            .size(12)
            .color(MUTED)
            .width(Fill),
        button("Done")
            .style(button::primary)
            .on_press(Message::Close),
    ]
    .spacing(12)
    .align_y(Center);

    theme::dialog(Icon::BookMarked, "Presets", WIDTH, body, footer)
}

/// The make and model rows of the cameras or the lenses. `make` and
/// `model` name the texts of an entry at an index.
fn equipment(
    items: &[Equipment],
    list: List,
    make: fn(usize) -> Entry,
    model: fn(usize) -> Entry,
) -> Vec<Element<'_, Message>> {
    items
        .iter()
        .enumerate()
        .map(|(index, item)| {
            entry_row(
                [
                    field("Make", &item.make, make(index)),
                    field("Model", &item.model, model(index)),
                ],
                list,
                index,
            )
        })
        .collect()
}

/// A section label, its rows (or a short note when the list is empty), and
/// the button that adds an entry to `list`.
fn section<'a>(
    label: &'a str,
    list: List,
    rows: Vec<Element<'a, Message>>,
) -> Element<'a, Message> {
    let rows = if rows.is_empty() {
        vec![text("No entries.").size(13).color(MUTED).into()]
    } else {
        rows
    };
    column![
        section_label(label),
        Column::with_children(rows).spacing(6),
        icon_button(Icon::Plus, "Add", Some(Message::Added(list))),
    ]
    .spacing(8)
    .into()
}

fn field<'a>(placeholder: &str, value: &'a str, entry: Entry) -> Element<'a, Message> {
    text_input(placeholder, value)
        .on_input(move |value| Message::Edited(entry, value))
        .width(Fill)
        .into()
}

/// The fields of one entry and its delete button.
fn entry_row<'a, const N: usize>(
    fields: [Element<'a, Message>; N],
    list: List,
    index: usize,
) -> Element<'a, Message> {
    let delete = button(icon(Icon::Trash2))
        .style(button::danger)
        .on_press(Message::Deleted(list, index));
    row(fields).push(delete).spacing(8).align_y(Center).into()
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use super::*;

    #[test]
    fn edits_change_the_entry_and_a_bad_iso_is_ignored() {
        let mut presets = Presets::seeded();
        update(
            Message::Edited(Entry::FilmName(0), "Portra".into()),
            &mut presets,
        );
        update(
            Message::Edited(Entry::FilmIso(0), "320".into()),
            &mut presets,
        );
        update(
            Message::Edited(Entry::FilmIso(0), "32O".into()),
            &mut presets,
        );
        assert_eq!(presets.films[0].name, "Portra");
        assert_eq!(presets.films[0].iso, NonZeroU32::new(320));

        update(
            Message::Edited(Entry::FilmIso(0), String::new()),
            &mut presets,
        );
        assert_eq!(presets.films[0].iso, None);
    }

    #[test]
    fn add_appends_an_empty_entry() {
        let mut presets = Presets::default();
        update(Message::Added(List::Cameras), &mut presets);
        update(
            Message::Edited(Entry::CameraModel(0), "FM2".into()),
            &mut presets,
        );
        update(Message::Added(List::Labs), &mut presets);
        assert_eq!(presets.cameras[0].model, "FM2");
        assert_eq!(presets.labs, [""]);
    }

    #[test]
    fn delete_removes_the_entry_and_ignores_a_bad_index() {
        let mut presets = Presets::seeded();
        let count = presets.films.len();
        update(Message::Deleted(List::Films, 0), &mut presets);
        update(Message::Deleted(List::Labs, 3), &mut presets);
        assert_eq!(presets.films.len(), count - 1);
        assert_ne!(presets.films[0].name, Presets::seeded().films[0].name);
    }
}
