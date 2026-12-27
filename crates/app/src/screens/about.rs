//! "About Inverso" dialog: the version, the license, the repository, and the
//! licenses of the third-party software in the app. It shows in place of the
//! settings dialog and has no state.

use iced::widget::{Column, button, column, container, row, scrollable, text};
use iced::{Element, Fill, clipboard};

use inverso_engine::PRINT_ENGINE_CREDIT;

use super::{Action, Destination};
use crate::theme::{self, Icon, MONO, MUTED, SANS_SEMIBOLD, icon_button, section_label};

/// The version of the app.
const VERSION: &str = env!("CARGO_PKG_VERSION");
/// The source code repository.
const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");
/// The licenses of the crates, the film data, and the fonts in the app.
/// scripts/third_party_notices.sh makes the file.
const NOTICES: &str = include_str!("../../../../THIRD-PARTY-NOTICES.txt");
/// The line between two licenses in `NOTICES`.
const SECTION_RULE: &str =
    "--------------------------------------------------------------------------------";

const LICENSE: &str = "Inverso is free software under the GNU General Public License v3.0 or \
    later, with no warranty. The film engine is under version 3.0 only, so this also applies to \
    the full app.";
const FILM_DATA_NOTE: &str = "The film and paper profiles are not changed. Kodak and Fujifilm are \
    trademarks of their owners. Inverso has no connection with them.";

/// Width of the dialog.
const WIDTH: f32 = 680.0;
/// Height of the scroll area with the notices.
const NOTICES_HEIGHT: f32 = 220.0;

#[derive(Debug, Clone)]
pub enum Message {
    /// Goes back to the settings dialog.
    Close,
    /// Puts the repository address on the clipboard.
    CopyLink,
}

/// Applies `message`: the dialog has no state, so each message is an action.
pub fn update(message: Message) -> Action<Message> {
    match message {
        Message::Close => Action::Navigate(Destination::Settings),
        Message::CopyLink => Action::Run(clipboard::write(REPOSITORY.to_owned())),
    }
}

/// The dialog with the facts about the app and the notices.
pub fn view<'a>() -> Element<'a, Message> {
    let body = column![
        row![
            text("Inverso").size(16).font(SANS_SEMIBOLD),
            text(format!("v{VERSION}")).font(MONO).color(MUTED),
        ]
        .spacing(10)
        .align_y(iced::Center),
        text(LICENSE).size(12).color(MUTED),
        row![
            text(REPOSITORY).font(MONO).size(12).width(Fill),
            icon_button(Icon::Copy, "Copy link", Some(Message::CopyLink)),
        ]
        .spacing(12)
        .align_y(iced::Center)
        .padding([8, 0]),
        theme::rule(),
        section_label("Digital prints"),
        text(PRINT_ENGINE_CREDIT).size(12),
        text(FILM_DATA_NOTE).size(12).color(MUTED),
        theme::rule(),
        section_label("Third-party notices"),
        container(scrollable(notices()).spacing(8)).height(NOTICES_HEIGHT),
    ]
    .spacing(8)
    .padding(iced::Padding::ZERO.bottom(12));

    let footer = row![
        text("The packages contain the same notices in THIRD-PARTY-NOTICES.txt.")
            .size(12)
            .color(MUTED)
            .width(Fill),
        button("Done")
            .style(button::primary)
            .on_press(Message::Close),
    ]
    .spacing(12)
    .align_y(iced::Center);

    theme::dialog(Icon::Info, "About Inverso", WIDTH, body, footer)
}

/// The notices with one text for each license: the window draws only the
/// texts in view, not the full file.
fn notices<'a>() -> Column<'a, Message> {
    let sections = notice_sections().map(|section| text(section).font(MONO).size(11).into());
    Column::with_children(sections).spacing(16)
}

fn notice_sections() -> impl Iterator<Item = &'static str> {
    NOTICES.split(SECTION_RULE).map(str::trim)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notices_split_into_one_section_per_license() {
        let sections: Vec<&str> = notice_sections().collect();
        assert!(
            sections[0].starts_with("Inverso third-party notices"),
            "the first section is the overview"
        );
        assert!(
            sections.len() > 10,
            "only {} sections: the rule line does not match the file",
            sections.len()
        );
        assert!(
            sections
                .iter()
                .any(|section| section.contains("SIL OPEN FONT LICENSE"))
        );
        assert!(
            sections
                .iter()
                .any(|section| section.contains("BEGIN CC BY-SA 4.0 LICENSE TEXT")),
            "the license of the film data is missing"
        );
    }
}
