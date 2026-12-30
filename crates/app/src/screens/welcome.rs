//! Start screen: make a new roll or a session of digital prints, or open a
//! project. The recent projects show as film canisters or memory cards with a
//! box-end card.

use std::path::{Path, PathBuf};

use iced::widget::text::{LineHeight, Wrapping};
use iced::widget::{
    button, column, container, image, responsive, row, scrollable, space, stack, text, tooltip,
};
use iced::{Background, Border, Center, Color, Element, Fill, Task, Theme, color};
use inverso_engine::Film;
use inverso_project::{
    FileKind, FilmType, PROJECT_FILE_NAME, PrintSession, ProjectError, Roll, file_kind,
};

use super::{Action, Destination, file_dialog, load_session, on_thread, open_folder, roll_name};
use crate::theme::{
    self, AMBER, Icon, MONO, MUTED, SANS_SEMIBOLD, icon, icon_button, section_label,
};
use crate::widgets::film::CANISTER_SIZE;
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
/// Text size of the detail lines on a box-end card.
const DETAIL_SIZE: f32 = 11.0;
/// Widths of the blocks in place of the two detail lines.
const SKELETON_LINE_WIDTHS: [f32; 2] = [120.0, 70.0];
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
    details: LoadState,
}

/// The progress of the load of a recent project.
#[derive(Debug)]
enum LoadState {
    Loading,
    Loaded(Details),
    /// The file does not load.
    NotFound,
}

/// What a card shows below the name.
#[derive(Debug, Clone)]
pub struct Details {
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
    fn new(file: PathBuf) -> Self {
        Self {
            name: roll_name(&file),
            file,
            details: LoadState::Loading,
        }
    }

    fn band(&self) -> Color {
        match &self.details {
            LoadState::Loading => theme::SKELETON_ON_PAPER,
            LoadState::Loaded(details) => match details.media {
                Media::Film(film) => film_band(film),
                Media::Digital => theme::SD_CARD,
            },
            LoadState::NotFound => MISSING_BAND,
        }
    }

    fn picture(&self) -> Element<'_, Message> {
        match &self.details {
            LoadState::Loading => {
                skeleton_block(CANISTER_SIZE.width, CANISTER_SIZE.height, theme::SKELETON)
            }
            LoadState::Loaded(details) => match details.media {
                Media::Film(film) => canister(film_band(film), film.to_string()),
                Media::Digital => sd_card("PRINT".to_owned()),
            },
            LoadState::NotFound => canister(MISSING_BAND, "?".to_owned()),
        }
    }

    /// The two lines below the name. They have the same height in each load
    /// state, so the cards of one row have the same height and nothing moves
    /// when the details come.
    fn detail_lines(&self) -> [Element<'_, Message>; 2] {
        match &self.details {
            LoadState::Loading => SKELETON_LINE_WIDTHS.map(skeleton_line),
            LoadState::Loaded(details) => [detail_line(&details.film), detail_line(&details.count)],
            // The blank line is a space, so it keeps its height.
            LoadState::NotFound => [detail_line("Not found"), detail_line(" ")],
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
    /// The load of the recent project at this path ended; `None` if the file
    /// does not load.
    DetailsLoaded(PathBuf, Option<Details>),
    /// The file that the user chose in the dialog, `None` on cancel.
    ProjectChosen(Option<PathBuf>),
    /// Remove a project that does not load from the recent rolls.
    Forget(PathBuf),
    /// Open the folder of a project in the file manager.
    OpenFolder(PathBuf),
    OpenSettings,
}

impl State {
    /// Makes the welcome screen with the names of `recent_projects`. The cards
    /// are skeletons until [`Self::load_details`] gives the details.
    pub fn new(recent_projects: Vec<PathBuf>) -> Self {
        Self {
            recent: recent_projects
                .into_iter()
                .map(RecentProject::new)
                .collect(),
            default_folder: None,
        }
    }

    /// Loads the details of the recent projects. Each project has its own
    /// thread, so a slow network drive does not delay the other cards.
    pub fn load_details(&self) -> Task<Message> {
        Task::batch(
            self.recent
                .iter()
                .map(|recent| load_details(recent.file.clone())),
        )
    }

    /// The list has exactly these project files, in this order.
    pub fn has_recent_projects(&self, files: &[PathBuf]) -> bool {
        self.recent.iter().map(|recent| &recent.file).eq(files)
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
            Message::DetailsLoaded(file, details) => {
                // The user can remove the project before its details come.
                if let Some(recent) = self.recent.iter_mut().find(|recent| recent.file == file) {
                    recent.details = details.map_or(LoadState::NotFound, LoadState::Loaded);
                }
                Action::None
            }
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

    /// The number of cards that wait for their details.
    #[cfg(test)]
    pub(crate) fn loading_count(&self) -> usize {
        let is_loading = |recent: &&RecentProject| matches!(recent.details, LoadState::Loading);
        self.recent.iter().filter(is_loading).count()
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

/// Loads the details of the project `file` in the background, because a file on
/// a network drive can block for a long time.
fn load_details(file: PathBuf) -> Task<Message> {
    let project = file.clone();
    let details = on_thread(move || Details::load(&project).ok());
    Task::perform(details, move |details| {
        Message::DetailsLoaded(file.clone(), details.ok().flatten())
    })
}

/// "Film · format", then "· film stock" when the metadata has one.
fn film_format(roll: &Roll) -> String {
    let film_format = format!("{} · {}", roll.film, roll.format);
    match roll.metadata.film_stock.as_str() {
        "" => film_format,
        stock => format!("{film_format} · {stock}"),
    }
}

/// A detail of a project on one line of its box-end card.
fn detail_line(detail: &str) -> Element<'_, Message> {
    text(detail)
        .font(MONO)
        .size(DETAIL_SIZE)
        .color(CARD_INK)
        .wrapping(Wrapping::None)
        .into()
}

/// A block of `width` in the center of a line as high as a [`detail_line`].
fn skeleton_line(width: f32) -> Element<'static, Message> {
    let line_height = LineHeight::default().to_absolute(DETAIL_SIZE.into()).0;
    container(skeleton_block(width, DETAIL_SIZE, theme::SKELETON_ON_PAPER))
        .center_y(line_height)
        .into()
}

/// A plain block in place of content that loads.
fn skeleton_block(width: f32, height: f32, color: Color) -> Element<'static, Message> {
    container(space())
        .width(width)
        .height(height)
        .style(move |_theme: &Theme| {
            container::Style::default()
                .background(Background::Color(color))
                .border(Border::default().rounded(4))
        })
        .into()
}

/// A picture with the box-end card of a recent project. A click opens the
/// project. In the corner, a button opens its folder; a project that does not
/// load has a button that removes it from the list.
fn recent_card(recent: &RecentProject) -> Element<'_, Message> {
    let band = recent.band();
    let [first, second] = recent.detail_lines();
    let box_end = container(column![roll_title(&recent.name), first, second].spacing(2))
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
        match recent.details {
            LoadState::Loading | LoadState::Loaded(_) => (
                Icon::FolderOpen,
                "Open the folder",
                button::secondary,
                Message::OpenFolder(recent.file.clone()),
            ),
            LoadState::NotFound => (
                Icon::Trash2,
                "Remove from the list",
                button::danger,
                Message::Forget(recent.file.clone()),
            ),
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

    fn details() -> Details {
        Details::of_roll(&Roll::new(FilmType::C41, FilmFormat::Mm35, Vec::new()))
    }

    /// A start screen with the projects "a" and "b", and their files.
    fn two_projects() -> (State, [PathBuf; 2]) {
        let files = ["/rolls/a/inverso.toml", "/rolls/b/inverso.toml"].map(PathBuf::from);
        (State::new(files.to_vec()), files)
    }

    #[test]
    fn a_new_state_has_all_names_and_shows_skeletons() {
        let (state, _) = two_projects();
        let names: Vec<_> = state.recent.iter().map(|recent| &recent.name).collect();
        assert_eq!(names, ["a", "b"]);
        for recent in &state.recent {
            assert!(matches!(recent.details, LoadState::Loading));
            assert_ne!(recent.band(), MISSING_BAND);
        }
    }

    #[test]
    fn a_result_fills_only_its_own_card() {
        let (mut state, [_, second]) = two_projects();
        let _ = state.update(Message::DetailsLoaded(second, Some(details())));
        assert!(matches!(state.recent[0].details, LoadState::Loading));
        assert!(matches!(state.recent[1].details, LoadState::Loaded(_)));
    }

    #[test]
    fn a_failed_load_shows_as_not_found() {
        let (mut state, [first, _]) = two_projects();
        let loaded = Details::load(&first).ok();
        let _ = state.update(Message::DetailsLoaded(first, loaded));
        assert!(matches!(state.recent[0].details, LoadState::NotFound));
        assert_eq!(state.recent[0].band(), MISSING_BAND);
    }

    #[test]
    fn a_result_for_a_removed_project_changes_nothing() {
        let (mut state, [first, second]) = two_projects();
        let _ = state.update(Message::Forget(first.clone()));
        let _ = state.update(Message::DetailsLoaded(first, Some(details())));
        assert!(state.has_recent_projects(&[second]));
        assert!(matches!(state.recent[0].details, LoadState::Loading));
    }

    #[test]
    fn a_click_opens_a_project_before_its_details_are_there() {
        let (mut state, [first, _]) = two_projects();
        let action = state.update(Message::ProjectChosen(Some(first.clone())));
        assert!(matches!(action, Action::OpenProject(file) if file == first));
    }

    #[test]
    fn a_session_card_shows_the_film_and_the_digital_prints_mark() {
        let dir = std::env::temp_dir().join(format!("inverso-card-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("renamed.toml");
        let mut session = PrintSession::new(PRINT_ENGINE, vec![SessionPhoto::new("a.raf")]);
        session.settings.print.film = "kodak_ektar_100".into();
        inverso_project::save_session(&session, &file).unwrap();

        let details = Details::load(&file).unwrap();

        assert_eq!(details.media, Media::Digital);
        assert!(details.film.contains("Ektar 100"), "{}", details.film);
        assert_eq!(details.count, "Digital prints · 1 photo(s)");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
