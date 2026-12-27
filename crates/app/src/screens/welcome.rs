//! Start screen: make a new roll or a session of digital prints, or open a
//! project. The recent projects show as film canisters or memory cards with a
//! box-end card.

use std::path::{Path, PathBuf};

use iced::widget::text::Wrapping;
use iced::widget::{
    button, column, container, image, responsive, row, scrollable, space, stack, text, tooltip,
};
use iced::{Background, Border, Center, Color, Element, Fill, Task, Theme, color};
use inverso_engine::Film;
use inverso_project::{
    FileKind, FilmType, PROJECT_FILE_NAME, PrintSession, ProjectError, Roll, file_kind,
};

use super::{Action, Destination, file_dialog, load_session, open_folder, roll_name};
use crate::theme::{
    self, AMBER, Icon, MONO, MUTED, SANS_SEMIBOLD, icon, icon_button, section_label,
};
use crate::widgets::{album, canister, sd_card};

/// Size of the app icon in the top bar, in logical pixels.
const LOGO_SIZE: f32 = 35.0;
/// Width of the cards that start or open a document.
const START_PANEL_WIDTH: f32 = 400.0;
/// Number of recent rolls in one row of cards.
const CARDS_PER_ROW: usize = 3;
/// The paper of a box-end card.
const CARD_PAPER: Color = color!(0xf1e8da);
const CARD_INK: Color = color!(0x2a221c);
/// Text size of the roll name on a box-end card.
const TITLE_SIZE: f32 = 15.0;
// shortcut: a fixed mean character width estimates where to cut a name; it
// cuts a little early for narrow letters, measure the text if that matters.
/// Mean width of a character of the title font, in em.
const CHAR_WIDTH_EM: f32 = 0.6;
/// The band of a canister whose project does not load.
const MISSING_BAND: Color = color!(0x6b625a);

/// A recent project with what the box-end card shows.
#[derive(Debug)]
struct RecentProject {
    file: PathBuf,
    /// Name of the folder that holds the project file.
    name: String,
    /// `None` if the file does not load.
    details: Option<Details>,
}

/// What a card shows below the name.
#[derive(Debug)]
struct Details {
    media: Media,
    /// Roll: film, format, and the film stock if the user entered it.
    /// Session: the simulated film.
    film: String,
    /// The number of frames or photos.
    count: String,
}

/// The picture of a card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Media {
    /// A roll of this film type.
    Film(FilmType),
    /// A session of digital prints.
    Digital,
}

impl RecentProject {
    // shortcut: loads each recent project on the UI thread; the files are
    // small, move the loads to a task if the list grows or opens slowly.
    fn load(file: PathBuf) -> Self {
        let details = Details::load(&file).ok();
        Self {
            name: roll_name(&file),
            file,
            details,
        }
    }

    fn band(&self) -> Color {
        match self.details.as_ref().map(|details| details.media) {
            Some(Media::Film(film)) => film_band(film),
            Some(Media::Digital) => theme::SD_CARD,
            None => MISSING_BAND,
        }
    }

    fn picture(&self) -> Element<'_, Message> {
        match self.details.as_ref().map(|details| details.media) {
            Some(Media::Film(film)) => canister(film_band(film), film.to_string()),
            Some(Media::Digital) => sd_card("PRINT".to_owned()),
            None => canister(MISSING_BAND, "?".to_owned()),
        }
    }
}

impl Details {
    fn load(file: &Path) -> Result<Self, ProjectError> {
        Ok(match file_kind(file)? {
            FileKind::Roll => Self::of_roll(&inverso_project::load(file)?),
            FileKind::Session => Self::of_session(&load_session(file)?.session),
        })
    }

    fn of_roll(roll: &Roll) -> Self {
        Self {
            media: Media::Film(roll.film),
            film: film_format(roll),
            count: format!("{} frames", roll.frames.len()),
        }
    }

    fn of_session(session: &PrintSession) -> Self {
        let id = &session.settings.print.film;
        Self {
            media: Media::Digital,
            film: Film::by_id(id).map_or_else(|_| id.clone(), |film| film.name().to_owned()),
            count: format!("Digital prints · {} photo(s)", session.photos.len()),
        }
    }
}

#[derive(Debug, Default)]
pub struct State {
    /// Project files that the user opened or saved, the last one first.
    recent: Vec<RecentProject>,
    /// Where the "Open project" dialog starts; `None` lets the system choose.
    default_folder: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub enum Message {
    NewRoll,
    PrintPhotos,
    OpenProject,
    /// The file that the user chose in the dialog, `None` on cancel.
    ProjectChosen(Option<PathBuf>),
    /// Remove a project that does not load from the recent rolls.
    Forget(PathBuf),
    /// Open the folder of a project in the file manager.
    OpenFolder(PathBuf),
    OpenSettings,
}

impl State {
    /// Makes the welcome screen with the list of `recent_projects`.
    pub fn new(recent_projects: Vec<PathBuf>) -> Self {
        Self {
            recent: recent_projects
                .into_iter()
                .map(RecentProject::load)
                .collect(),
            default_folder: None,
        }
    }

    /// Sets the folder where the "Open project" dialog starts.
    pub fn set_default_folder(&mut self, folder: Option<PathBuf>) {
        self.default_folder = folder;
    }

    pub fn update(&mut self, message: Message) -> Action<Message> {
        match message {
            Message::NewRoll => Action::Navigate(Destination::RollSettings),
            Message::PrintPhotos => Action::Navigate(Destination::PrintImport),
            Message::OpenProject => Action::Run(Task::perform(
                file_dialog("Open a project", self.default_folder.as_deref())
                    .add_filter("Inverso project", &["toml"])
                    .set_file_name(PROJECT_FILE_NAME)
                    .pick_file(),
                |file| Message::ProjectChosen(file.map(|file| file.path().to_path_buf())),
            )),
            Message::ProjectChosen(None) => Action::None,
            Message::ProjectChosen(Some(file)) => Action::OpenProject(file),
            Message::Forget(file) => {
                self.recent.retain(|recent| recent.file != file);
                Action::ForgetRecentProject(file)
            }
            Message::OpenSettings => Action::Navigate(Destination::Settings),
            Message::OpenFolder(file) => {
                open_folder(&file);
                Action::None
            }
        }
    }

    pub fn view(&self) -> Element<'_, Message> {
        let header = container(
            row![
                theme::app_icon().map(|logo| image(logo).width(LOGO_SIZE).height(LOGO_SIZE)),
                text("Inverso").font(SANS_SEMIBOLD).size(18),
                space().width(Fill),
                icon_button(Icon::Settings, "Settings", Some(Message::OpenSettings)),
            ]
            .spacing(10)
            .align_y(Center),
        )
        .padding([10, 24])
        .width(Fill)
        .style(theme::chrome);
        let body = row![self.start_panel(), self.recent_projects_view()]
            .spacing(48)
            .padding([40, 48]);
        column![header, body].into()
    }

    /// The cards that start a roll or a session, or open one.
    fn start_panel(&self) -> Element<'_, Message> {
        let loader = section(
            canister(AMBER, "NEW".to_owned()),
            "Drop scans, a folder, or a project file on the window",
            button(
                row![icon(Icon::FolderPlus), text("New roll")]
                    .spacing(6)
                    .align_y(Center),
            )
            .style(button::primary)
            .on_press(Message::NewRoll),
        );
        let photos = section(
            sd_card("NEW".to_owned()),
            "For digital photos from a camera, not for film scans",
            icon_button(
                Icon::Images,
                "Print digital photos…",
                Some(Message::PrintPhotos),
            ),
        );
        let opener = section(
            album(),
            "Continue a roll or a session of digital prints from its file",
            icon_button(
                Icon::FolderOpen,
                "Open project…",
                Some(Message::OpenProject),
            ),
        );
        let cards = column![
            text("Load a new roll").font(SANS_SEMIBOLD).size(36),
            text(
                "Inverso finds the frames, reads the film base, \
                 and converts the full roll."
            )
            .size(15)
            .color(MUTED),
            loader,
            photos,
            opener,
        ]
        .spacing(20)
        .width(START_PANEL_WIDTH);
        // A low window cannot show the three cards.
        scrollable(cards).into()
    }

    fn recent_projects_view(&self) -> Element<'_, Message> {
        let mut cards = column![].spacing(20);
        for chunk in self.recent.chunks(CARDS_PER_ROW) {
            cards = cards.push(row(chunk.iter().map(recent_card)).spacing(20));
        }
        let content: Element<'_, Message> = if self.recent.is_empty() {
            text("Rolls and digital prints that you open or save show here.")
                .color(MUTED)
                .into()
        } else {
            scrollable(cards).height(Fill).into()
        };
        column![section_label("Recent projects"), content]
            .spacing(16)
            .width(Fill)
            .into()
    }
}

/// A panel of the start screen: a picture at the left, and a hint and the
/// button that starts the action at the right. Three panels fit in the
/// default window height.
fn section<'a>(
    picture: Element<'a, Message>,
    hint: &'a str,
    action: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    container(
        row![
            picture,
            column![text(hint).size(13).color(MUTED), action.into()].spacing(16),
        ]
        .spacing(16)
        .align_y(Center),
    )
    .padding(24)
    .width(Fill)
    .style(drop_zone)
    .into()
}

/// A canister with the box-end card of a recent roll. A click opens it. In
/// the corner, a roll that loads has a button that opens its folder; a roll
/// that does not load has a button that removes it from the list.
/// "Film · format", then "· film stock" when the metadata has one.
fn film_format(roll: &Roll) -> String {
    let film_format = format!("{} · {}", roll.film, roll.format);
    match roll.metadata.film_stock.as_str() {
        "" => film_format,
        stock => format!("{film_format} · {stock}"),
    }
}

fn recent_card(recent: &RecentProject) -> Element<'_, Message> {
    // Each card has the same three lines of text that do not wrap, so the
    // cards of one row have the same height. The blank line is a space,
    // so it keeps its height.
    let (first, second) = recent
        .details
        .as_ref()
        .map_or(("Not found", " "), |details| {
            (details.film.as_str(), details.count.as_str())
        });
    let band = recent.band();
    let box_end = container(
        column![
            roll_title(&recent.name),
            text(first)
                .font(MONO)
                .size(11)
                .color(CARD_INK)
                .wrapping(Wrapping::None),
            text(second)
                .font(MONO)
                .size(11)
                .color(CARD_INK)
                .wrapping(Wrapping::None),
        ]
        .spacing(2),
    )
    .padding([10, 12])
    .width(Fill)
    .clip(true)
    .style(move |_theme: &Theme| box_end_card(band));
    let open = button(column![recent.picture(), box_end].spacing(12))
        .padding(16)
        .width(Fill)
        .style(card)
        .on_press(Message::ProjectChosen(Some(recent.file.clone())));
    let (glyph, tip, style, message): (_, _, fn(&Theme, button::Status) -> button::Style, _) =
        if recent.details.is_some() {
            (
                Icon::FolderOpen,
                "Open the folder",
                button::secondary,
                Message::OpenFolder(recent.file.clone()),
            )
        } else {
            (
                Icon::Trash2,
                "Remove from the list",
                button::danger,
                Message::Forget(recent.file.clone()),
            )
        };
    let corner = tooltip(
        button(icon(glyph)).style(style).on_press(message),
        container(text(tip).size(12))
            .padding([4, 8])
            .style(container::rounded_box),
        tooltip::Position::Left,
    );
    stack![open, container(corner).padding(8).align_right(Fill)].into()
}

/// The name of a roll on one line. A name that is too long ends in "…",
/// and the full name shows on hover.
fn roll_title(name: &str) -> Element<'_, Message> {
    let line = responsive(move |size| {
        let shown = ellipsize(name, size.width / (TITLE_SIZE * CHAR_WIDTH_EM));
        let title = text(shown.clone())
            .font(SANS_SEMIBOLD)
            .size(TITLE_SIZE)
            .color(CARD_INK)
            .wrapping(Wrapping::None);
        if shown == name {
            return title.into();
        }
        tooltip(
            title,
            container(text(name).size(12))
                .padding([4, 8])
                .style(container::rounded_box),
            tooltip::Position::Top,
        )
        .into()
    });
    // A responsive line needs a fixed height inside the scrollable list.
    container(line).height(TITLE_SIZE * 1.4).into()
}

/// `name`, cut to `max_chars` characters with "…" at the end if it is longer.
fn ellipsize(name: &str, max_chars: f32) -> String {
    let max = max_chars.floor().max(1.0) as usize;
    if name.chars().count() <= max {
        return name.to_owned();
    }
    let mut shown: String = name.chars().take(max - 1).collect();
    shown.push('…');
    shown
}

/// The canister band color of a film type.
fn film_band(film: FilmType) -> Color {
    match film {
        FilmType::C41 => AMBER,
        FilmType::Bw => theme::BW_CANISTER,
        FilmType::E6 => theme::E6_CANISTER,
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
    use inverso_engine::PRINT_ENGINE;
    use inverso_project::{FilmFormat, SessionPhoto};

    use super::*;

    #[test]
    fn long_names_end_in_an_ellipsis() {
        assert_eq!(ellipsize("Trieste", 10.0), "Trieste");
        assert_eq!(ellipsize("Trieste 2026", 8.5), "Trieste…");
        assert_eq!(ellipsize("Trieste", 0.0), "…");
    }

    #[test]
    fn roll_name_is_the_folder_of_the_project_file() {
        let file = Path::new("/rolls/Trieste/inverso.toml");
        assert_eq!(roll_name(file), "Trieste");
    }

    #[test]
    fn forget_removes_the_project_from_the_list() {
        let file = PathBuf::from("/no/such/roll/inverso.toml");
        let mut state = State::new(vec![file.clone()]);
        let action = state.update(Message::Forget(file.clone()));
        assert!(matches!(action, Action::ForgetRecentProject(forgotten) if forgotten == file));
        assert!(state.recent.is_empty());
    }

    #[test]
    fn card_shows_the_film_stock_only_when_set() {
        let mut roll = Roll::new(FilmType::C41, FilmFormat::Mm35, Vec::new());
        let plain = film_format(&roll);
        roll.metadata.film_stock = "Kodak Portra 400".into();

        assert_eq!(film_format(&roll), format!("{plain} · Kodak Portra 400"));
        assert!(!plain.contains("Portra"));
    }

    #[test]
    fn missing_project_shows_as_not_found() {
        let recent = RecentProject::load(PathBuf::from("/no/such/roll/inverso.toml"));
        assert!(recent.details.is_none());
        assert_eq!(recent.band(), MISSING_BAND);
    }

    #[test]
    fn a_session_card_shows_the_film_and_the_digital_prints_mark() {
        let dir = std::env::temp_dir().join(format!("inverso-card-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("renamed.toml");
        let mut session = PrintSession::new(PRINT_ENGINE, vec![SessionPhoto::new("a.raf")]);
        session.settings.print.film = "kodak_ektar_100".into();
        inverso_project::save_session(&session, &file).unwrap();

        let details = RecentProject::load(file).details.unwrap();

        assert_eq!(details.media, Media::Digital);
        assert!(details.film.contains("Ektar 100"), "{}", details.film);
        assert_eq!(details.count, "Digital prints · 1 photo(s)");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
