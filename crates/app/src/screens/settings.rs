//! App settings dialog. It opens over any screen and shows the settings of
//! the app state directly, so it has no state of its own: each change saves
//! the settings at once.

use std::path::Path;

use iced::widget::{button, column, container, row, space, text, toggler};
use iced::{Element, Fill};

use super::Action;
use crate::settings::Settings;
use crate::theme::{self, AMBER, Icon, MONO, MUTED, SANS_SEMIBOLD, icon, section_label};
use crate::widgets::sprocket_band;

/// Width of the dialog.
const WIDTH: f32 = 560.0;
/// Height of the sprocket band on top of the dialog.
const SPROCKET_HEIGHT: f32 = 14.0;

#[derive(Debug, Clone)]
pub enum Message {
    Close,
    AutoSaveToggled(bool),
    CheckFirstToggled(bool),
}

/// Applies `message` to a copy of `settings`. A change asks the app to save
/// the copy.
pub fn update(message: Message, settings: &Settings) -> Action<Message> {
    let mut changed = settings.clone();
    match message {
        Message::Close => return Action::Back,
        Message::AutoSaveToggled(auto_save) => changed.auto_save = auto_save,
        Message::CheckFirstToggled(first) => changed.frames_to_check_first = first,
    }
    Action::SaveSettings(changed)
}

/// The dialog for `settings`, stored at `path`.
pub fn view<'a>(settings: &'a Settings, path: Option<&'a Path>) -> Element<'a, Message> {
    let title = row![
        icon(Icon::Settings).color(AMBER),
        text("Settings").size(20).font(SANS_SEMIBOLD),
        space().width(Fill),
        button(icon(Icon::X))
            .style(button::secondary)
            .on_press(Message::Close),
    ]
    .spacing(10)
    .align_y(iced::Center);

    let order = if settings.frames_to_check_first {
        "Frames to check first, then the other frames."
    } else {
        "Roll order. The \"Check\" badge marks the frames to check."
    };
    let options = column![
        section_label("Project"),
        option(
            "Save the project automatically",
            "Saves the open roll 1 s after each change.",
            settings.auto_save,
            Message::AutoSaveToggled,
        ),
        space().height(14),
        section_label("Roll grid"),
        option(
            "Show the frames to check first",
            order,
            settings.frames_to_check_first,
            Message::CheckFirstToggled,
        ),
    ];

    let file = path.map_or_else(
        || "Not saved: the system has no config folder".to_owned(),
        |path| format!("{} · v{}", path.display(), settings.version),
    );
    let footer = row![
        text(file).font(MONO).size(12).color(MUTED).width(Fill),
        button("Done")
            .style(button::primary)
            .on_press(Message::Close),
    ]
    .spacing(12)
    .align_y(iced::Center);

    let content = column![
        container(sprocket_band(SPROCKET_HEIGHT, theme::SPROCKET_HOLE))
            .padding([0, 12])
            .style(theme::film_strip),
        container(title).padding([16, 24]),
        container(options).padding([0, 24]),
        separator(),
        container(footer).padding([14, 24]),
    ]
    .spacing(6);
    container(content)
        .width(WIDTH)
        .style(theme::menu_style)
        .clip(true)
        .into()
}

/// One on/off setting with a short description and a separator under it.
fn option<'a>(
    label: &'a str,
    description: &'a str,
    value: bool,
    on_toggle: fn(bool) -> Message,
) -> Element<'a, Message> {
    column![
        row![
            column![
                text(label).size(14),
                text(description).size(12).color(MUTED)
            ]
            .spacing(2)
            .width(Fill),
            toggler(value).on_toggle(on_toggle),
        ]
        .spacing(16)
        .align_y(iced::Center)
        .padding([12, 0]),
        separator(),
    ]
    .into()
}

fn separator<'a>() -> Element<'a, Message> {
    container(space())
        .width(Fill)
        .height(1)
        .style(theme::divider)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggle_saves_a_changed_copy() {
        let settings = Settings::default();
        let Action::SaveSettings(changed) = update(Message::CheckFirstToggled(true), &settings)
        else {
            panic!("a toggle must save the settings");
        };
        assert!(changed.frames_to_check_first);
        assert!(!settings.frames_to_check_first);
    }
}
