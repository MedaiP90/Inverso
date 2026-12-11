//! Start screen: make a new roll or open a project. The recent projects
//! show as film canisters with a box-end card.

use std::path::{Path, PathBuf};

use iced::widget::{button, column, container, row, scrollable, space, text};
use iced::{Background, Border, Center, Color, Element, Fill, Task, Theme, color};
use inverso_project::{FilmType, PROJECT_FILE_NAME, Roll};

use super::{Action, Destination};
use crate::theme::{
    self, AMBER, Icon, MONO, MUTED, SANS_SEMIBOLD, icon, icon_button, section_label,
};
use crate::widgets::canister;

/// Number of recent rolls in one row of cards.
const CARDS_PER_ROW: usize = 3;
/// The paper of a box-end card.
const CARD_PAPER: Color = color!(0xf1e8da);
const CARD_INK: Color = color!(0x2a221c);
/// The band of a canister whose project does not load.
const MISSING_BAND: Color = color!(0x6b625a);

/// A recent project with what the box-end card shows.
#[derive(Debug)]
struct RecentRoll {
    file: PathBuf,
    /// Name of the folder that holds the project file.
    name: String,
    /// Film, format, and frame count; `None` if the file does not load.
    details: Option<RollDetails>,
}

#[derive(Debug)]
struct RollDetails {
    film: FilmType,
    summary: String,
}

impl RecentRoll {
    // shortcut: loads each recent project on the UI thread; the files are
    // small, move the loads to a task if the list grows or opens slowly.
    fn load(file: PathBuf) -> Self {
        let details = inverso_project::load(&file)
            .ok()
            .map(|roll| RollDetails::of(&roll));
        Self {
            name: roll_name(&file),
            file,
            details,
        }
    }

    fn band(&self) -> Color {
        match &self.details {
            Some(details) => film_band(details.film),
            None => MISSING_BAND,
        }
    }
}

impl RollDetails {
    fn of(roll: &Roll) -> Self {
        Self {
            film: roll.film,
            summary: format!(
                "{} · {} · {} frames",
                roll.film,
                roll.format,
                roll.frames.len()
            ),
        }
    }
}

#[derive(Debug, Default)]
pub struct State {
    /// Project files that the user opened or saved, the last one first.
    recent: Vec<RecentRoll>,
}

#[derive(Debug, Clone)]
pub enum Message {
    NewRoll,
    OpenProject,
    /// The file that the user chose in the dialog, `None` on cancel.
    ProjectChosen(Option<PathBuf>),
    OpenSettings,
}

impl State {
    /// Makes the welcome screen with the list of `recent_projects`.
    pub fn new(recent_projects: Vec<PathBuf>) -> Self {
        Self {
            recent: recent_projects.into_iter().map(RecentRoll::load).collect(),
        }
    }

    pub fn update(&mut self, message: Message) -> Action<Message> {
        match message {
            Message::NewRoll => Action::Navigate(Destination::RollSettings),
            Message::OpenProject => Action::Run(Task::perform(
                async {
                    let file = rfd::AsyncFileDialog::new()
                        .set_title("Open a project")
                        .add_filter("Inverso project", &["toml"])
                        .set_file_name(PROJECT_FILE_NAME)
                        .pick_file()
                        .await?;
                    Some(file.path().to_path_buf())
                },
                Message::ProjectChosen,
            )),
            Message::ProjectChosen(None) => Action::None,
            Message::ProjectChosen(Some(file)) => Action::OpenProject(file),
            Message::OpenSettings => Action::Navigate(Destination::Settings),
        }
    }

    pub fn view(&self) -> Element<'_, Message> {
        let header = container(
            row![
                text("Inverso").font(SANS_SEMIBOLD).size(18),
                space().width(Fill),
                icon_button(Icon::Settings, "Settings", Some(Message::OpenSettings)),
            ]
            .align_y(Center),
        )
        .padding([10, 24])
        .width(Fill)
        .style(theme::chrome);
        let body = row![self.new_roll(), self.recent_rolls()]
            .spacing(48)
            .padding([40, 48]);
        column![header, body].into()
    }

    fn new_roll(&self) -> Element<'_, Message> {
        let loader = container(
            column![
                canister(AMBER, "NEW".to_owned()),
                text("Drop scans, a folder, or a project file on the window")
                    .size(13)
                    .color(MUTED),
                button(
                    row![icon(Icon::FolderPlus), text("New roll")]
                        .spacing(6)
                        .align_y(Center),
                )
                .style(button::primary)
                .on_press(Message::NewRoll),
            ]
            .spacing(16)
            .align_x(Center),
        )
        .padding(24)
        .center_x(Fill)
        .style(drop_zone);
        column![
            text("Load a new roll").font(SANS_SEMIBOLD).size(36),
            text(
                "Inverso finds the frames, reads the film base, \
                 and converts the full roll."
            )
            .size(15)
            .color(MUTED),
            loader,
            icon_button(
                Icon::FolderOpen,
                "Open project…",
                Some(Message::OpenProject)
            ),
        ]
        .spacing(20)
        .width(400)
        .into()
    }

    fn recent_rolls(&self) -> Element<'_, Message> {
        let mut cards = column![].spacing(20);
        for chunk in self.recent.chunks(CARDS_PER_ROW) {
            cards = cards.push(row(chunk.iter().map(recent_card)).spacing(20));
        }
        let content: Element<'_, Message> = if self.recent.is_empty() {
            text("Rolls that you open or save show here.")
                .color(MUTED)
                .into()
        } else {
            scrollable(cards).height(Fill).into()
        };
        column![section_label("Recent rolls"), content]
            .spacing(16)
            .width(Fill)
            .into()
    }
}

/// A canister with the box-end card of a recent roll. A click opens it.
fn recent_card(recent: &RecentRoll) -> Element<'_, Message> {
    let label = recent
        .details
        .as_ref()
        .map_or_else(|| "?".to_owned(), |details| details.film.to_string());
    let summary = recent
        .details
        .as_ref()
        .map_or("Not found", |details| details.summary.as_str());
    let band = recent.band();
    let box_end = container(
        column![
            text(&recent.name)
                .font(SANS_SEMIBOLD)
                .size(15)
                .color(CARD_INK),
            text(summary).font(MONO).size(11).color(CARD_INK),
        ]
        .spacing(2),
    )
    .padding([10, 12])
    .width(Fill)
    .style(move |_theme: &Theme| box_end_card(band));
    button(column![canister(band, label), box_end].spacing(12))
        .padding(16)
        .width(Fill)
        .style(card)
        .on_press(Message::ProjectChosen(Some(recent.file.clone())))
        .into()
}

/// The name of a roll: the folder that holds its project file.
fn roll_name(file: &Path) -> String {
    file.parent()
        .and_then(Path::file_name)
        .unwrap_or(file.as_os_str())
        .to_string_lossy()
        .into_owned()
}

/// The canister band color of a film type.
fn film_band(film: FilmType) -> Color {
    match film {
        FilmType::C41 => AMBER,
    }
}

fn drop_zone(_theme: &Theme) -> container::Style {
    container::Style::default()
        .background(Background::Color(color!(0x221d19)))
        .border(
            Border::default()
                .color(color!(0x4a3f35))
                .width(2)
                .rounded(12),
        )
}

fn box_end_card(band: Color) -> container::Style {
    container::Style::default()
        .background(Background::Color(CARD_PAPER))
        .border(Border::default().color(band).width(2).rounded(4))
}

fn card(theme: &Theme, status: button::Status) -> button::Style {
    let background = match status {
        button::Status::Hovered | button::Status::Pressed => color!(0x2e2721),
        button::Status::Active | button::Status::Disabled => color!(0x26201b),
    };
    button::Style {
        background: Some(Background::Color(background)),
        text_color: theme.palette().text,
        border: Border::default().color(theme::DIVIDER).width(1).rounded(12),
        ..button::Style::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roll_name_is_the_folder_of_the_project_file() {
        let file = Path::new("/rolls/Trieste/inverso.toml");
        assert_eq!(roll_name(file), "Trieste");
    }

    #[test]
    fn missing_project_shows_as_not_found() {
        let recent = RecentRoll::load(PathBuf::from("/no/such/roll/inverso.toml"));
        assert!(recent.details.is_none());
        assert_eq!(recent.band(), MISSING_BAND);
    }
}
