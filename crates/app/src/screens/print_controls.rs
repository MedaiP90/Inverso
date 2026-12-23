//! The film, the paper, and the sliders of a digital print, for a side panel.
//! The controls show values and give changes. They do not know if the values
//! belong to a session or to a photo.

use iced::widget::{button, column, container, row, scrollable, slider, space, text};
use iced::{Center, Element, Fill};
use inverso_engine::{
    Film, FilmGroup, OutputPath, Paper, PaperLabel, PrintSettings, SuggestedSet,
    WHITE_BALANCE_RANGE, films, papers, suggested_sets,
};
use inverso_project::PrintOverrides;

use crate::theme::{self, Icon, MONO, MUTED, icon, section_label};

/// Step of the two exposure sliders in stops, as in the frame view.
const EXPOSURE_STEP: f32 = 0.05;
const WHITE_BALANCE_STEP: f32 = 0.01;
/// Space between the content and the edge of the panel.
const PANEL_PADDING: f32 = 20.0;
/// Width of the check mark column of a list.
const CHECK_WIDTH: f32 = 18.0;

/// The film groups with their titles, in the order of the film list.
const FILM_GROUPS: [(FilmGroup, &str); 4] = [
    (FilmGroup::ColorNegative, "Color negative"),
    (FilmGroup::Slide, "Slide"),
    (FilmGroup::BlackAndWhite, "Black and white"),
    (FilmGroup::Cinema, "Cinema"),
];

/// A slider for one number of the print settings. The default is zero.
struct Control {
    label: &'static str,
    range: (f32, f32),
    step: f32,
    /// Digits after the decimal point of the value on screen.
    decimals: usize,
    value: fn(&PrintSettings) -> f32,
    change: fn(f32) -> PrintOverrides,
}

const FILM_CONTROLS: [Control; 3] = [
    Control {
        label: "Exposure (EV)",
        range: PrintSettings::EXPOSURE_RANGE,
        step: EXPOSURE_STEP,
        decimals: 2,
        value: |settings| settings.exposure,
        change: |value| PrintOverrides {
            exposure: Some(value),
            ..PrintOverrides::default()
        },
    },
    Control {
        label: "Temperature",
        range: WHITE_BALANCE_RANGE,
        step: WHITE_BALANCE_STEP,
        decimals: 2,
        value: |settings| settings.temperature,
        change: |value| PrintOverrides {
            temperature: Some(value),
            ..PrintOverrides::default()
        },
    },
    Control {
        label: "Tint",
        range: WHITE_BALANCE_RANGE,
        step: WHITE_BALANCE_STEP,
        decimals: 2,
        value: |settings| settings.tint,
        change: |value| PrintOverrides {
            tint: Some(value),
            ..PrintOverrides::default()
        },
    },
];

const PRINT_CONTROLS: [Control; 3] = [
    Control {
        label: "Print exposure (EV)",
        range: PrintSettings::PRINT_EXPOSURE_RANGE,
        step: EXPOSURE_STEP,
        decimals: 2,
        value: |settings| settings.print_exposure,
        change: |value| PrintOverrides {
            print_exposure: Some(value),
            ..PrintOverrides::default()
        },
    },
    Control {
        label: "Magenta filter (CC)",
        range: PrintSettings::FILTER_RANGE,
        step: PrintSettings::FILTER_STEP,
        decimals: 0,
        value: |settings| settings.filter_magenta,
        change: |value| PrintOverrides {
            filter_magenta: Some(value),
            ..PrintOverrides::default()
        },
    },
    Control {
        label: "Yellow filter (CC)",
        range: PrintSettings::FILTER_RANGE,
        step: PrintSettings::FILTER_STEP,
        decimals: 0,
        value: |settings| settings.filter_yellow,
        change: |value| PrintOverrides {
            filter_yellow: Some(value),
            ..PrintOverrides::default()
        },
    },
];

impl Control {
    fn view(&'static self, settings: &PrintSettings) -> Element<'static, Message> {
        let value = (self.value)(settings);
        let (min, max) = self.range;
        let reset = (value != 0.0).then(|| Message::Selected((self.change)(0.0)));
        let header = row![
            text(self.label).size(12),
            space().width(Fill),
            text(format!("{value:+.0$}", self.decimals))
                .font(MONO)
                .size(12),
            button(icon(Icon::RotateCcw).size(12))
                .padding([2, 4])
                .style(button::text)
                .on_press_maybe(reset),
        ]
        .spacing(6)
        .align_y(Center);
        column![
            header,
            slider(min..=max, value, |value| Message::Moved((self.change)(
                self.snapped(value)
            )))
            .step(self.step)
            .on_release(Message::Released),
        ]
        .spacing(2)
        .into()
    }

    /// `value` on a full step. The slider counts from its minimum, so a rounding
    /// error can give a value near zero that shows as "-0.00".
    fn snapped(&self, value: f32) -> f32 {
        let steps = (value / self.step).round();
        // The sum changes -0.0 to 0.0.
        steps * self.step + 0.0
    }
}

/// A list that replaces the controls until the user selects an entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum List {
    Films,
    Papers,
}

/// State of the controls.
#[derive(Debug, Default)]
pub struct State {
    list: Option<List>,
}

#[derive(Debug, Clone)]
pub enum Message {
    ListOpened(List),
    ListClosed,
    /// The user selected these values with a click.
    Selected(PrintOverrides),
    /// A slider moved to this value.
    Moved(PrintOverrides),
    /// The user released a slider.
    Released,
}

/// What the user changed.
#[derive(Debug, PartialEq)]
pub enum Change {
    /// Set these values as one undo step.
    Set(PrintOverrides),
    /// One step of a drag of these values.
    Drag(PrintOverrides),
    DragEnd,
}

impl State {
    pub fn update(&mut self, message: Message) -> Option<Change> {
        match message {
            Message::ListOpened(list) => self.list = Some(list),
            Message::ListClosed => self.list = None,
            Message::Selected(values) => {
                self.list = None;
                return Some(Change::Set(values));
            }
            Message::Moved(values) => return Some(Change::Drag(values)),
            Message::Released => return Some(Change::DragEnd),
        }
        None
    }

    /// The film list or the paper list is open.
    pub fn is_list_open(&self) -> bool {
        self.list.is_some()
    }

    /// The controls with the values of `settings`, or the open list.
    pub fn view(&self, settings: &PrintSettings) -> Element<'_, Message> {
        // The project file is checked on load, so the film is known.
        let Ok(film) = Film::by_id(&settings.film) else {
            return space().into();
        };
        match (self.list, film.output_path()) {
            (Some(List::Films), _) => list_view("Film", film_list(film)),
            (Some(List::Papers), OutputPath::Print { default_paper }) => {
                let paper = selected_paper(settings, default_paper);
                list_view("Paper", paper_list(film, paper))
            }
            // An undo can bring back a positive film while the paper list is open.
            (Some(List::Papers), OutputPath::DirectScan) | (None, _) => {
                let content = column![
                    film_section(film, settings),
                    print_section(film, settings)
                        .map(|print| column![theme::rule(), print].spacing(16))
                ]
                .spacing(16);
                scrollable(container(content).padding(PANEL_PADDING)).into()
            }
        }
    }
}

fn film_section(film: &'static Film, settings: &PrintSettings) -> Element<'static, Message> {
    column![
        section_label("Film"),
        list_button(film.name(), List::Films),
        controls(&FILM_CONTROLS, settings),
    ]
    .spacing(12)
    .into()
}

/// The paper and the print controls. `None` for a positive film, which has no
/// print.
fn print_section(
    film: &'static Film,
    settings: &PrintSettings,
) -> Option<Element<'static, Message>> {
    let OutputPath::Print { default_paper } = film.output_path() else {
        return None;
    };
    let paper = selected_paper(settings, default_paper);
    let label = film.paper_label(paper).map(paper_label);
    let section = column![
        section_label("Print"),
        column![list_button(paper.name(), List::Papers), label].spacing(4),
        controls(&PRINT_CONTROLS, settings),
    ]
    .spacing(12);
    Some(section.into())
}

fn controls(controls: &'static [Control], settings: &PrintSettings) -> Element<'static, Message> {
    column(controls.iter().map(|control| control.view(settings)))
        .spacing(12)
        .into()
}

fn selected_paper(settings: &PrintSettings, default_paper: &'static Paper) -> &'static Paper {
    let own = settings.paper.as_deref();
    own.and_then(|id| Paper::by_id(id).ok())
        .unwrap_or(default_paper)
}

/// The button that shows the selected `name` and opens `list`.
fn list_button(name: &'static str, list: List) -> Element<'static, Message> {
    button(
        row![text(name).size(13).width(Fill), icon(Icon::ChevronRight)]
            .spacing(6)
            .align_y(Center),
    )
    .width(Fill)
    .style(button::secondary)
    .on_press(Message::ListOpened(list))
    .into()
}

/// The label of a paper, with a warning for a strong color cast.
fn paper_label(label: PaperLabel) -> Element<'static, Message> {
    let name = text(label.to_string()).size(11);
    if label == PaperLabel::StrongColorCast {
        let warning = icon(Icon::TriangleAlert).size(11).style(text::warning);
        return row![warning, name.style(text::warning)]
            .spacing(4)
            .align_y(Center)
            .into();
    }
    name.color(MUTED).into()
}

/// An open list with its title. The title stays in view while the list scrolls.
fn list_view(title: &'static str, list: Element<'static, Message>) -> Element<'static, Message> {
    let back = button(
        row![icon(Icon::ArrowLeft), text(title)]
            .spacing(6)
            .align_y(Center),
    )
    .style(button::text)
    .on_press(Message::ListClosed);
    column![
        container(back).padding([8, 8]),
        theme::rule(),
        scrollable(container(list).padding([12, 8])).height(Fill),
    ]
    .into()
}

/// The suggested sets, then the films in their groups.
fn film_list(selected: &'static Film) -> Element<'static, Message> {
    let sets = column![list_title("Suggested sets")]
        .extend(suggested_sets().iter().map(suggested_set_entry));
    let groups = FILM_GROUPS.into_iter().map(|(group, title)| {
        let films = films().iter().filter(move |film| film.group() == group);
        column![list_title(title)]
            .extend(films.map(|film| {
                let values = PrintOverrides {
                    film: Some(film.id().to_owned()),
                    ..PrintOverrides::default()
                };
                entry(film == selected, text(film.name()).size(13), values)
            }))
            .into()
    });
    column![sets].extend(groups).spacing(16).into()
}

fn suggested_set_entry(set: &'static SuggestedSet) -> Element<'static, Message> {
    let stock = match set.paper() {
        Some(paper) => format!("{} · {}", set.film().name(), paper.name()),
        None => set.film().name().to_owned(),
    };
    let content = column![text(set.name()).size(13), text(stock).size(11).color(MUTED)];
    entry(false, content, set_values(set))
}

/// The film and the paper of `set`, for one undo step.
fn set_values(set: &SuggestedSet) -> PrintOverrides {
    PrintOverrides {
        film: Some(set.film().id().to_owned()),
        paper: set.paper().map(|paper| paper.id().to_owned()),
        ..PrintOverrides::default()
    }
}

fn paper_list(film: &'static Film, selected: &'static Paper) -> Element<'static, Message> {
    let entries = sorted_papers(film).into_iter().map(|(label, paper)| {
        let content = row![text(paper.name()).size(13).width(Fill), paper_label(label)]
            .spacing(8)
            .align_y(Center);
        let values = PrintOverrides {
            paper: Some(paper.id().to_owned()),
            ..PrintOverrides::default()
        };
        entry(paper == selected, content, values)
    });
    column(entries).into()
}

/// All papers with their labels for `film`: the recommended paper, then the
/// others by label and name.
fn sorted_papers(film: &Film) -> Vec<(PaperLabel, &'static Paper)> {
    let mut papers: Vec<_> = papers()
        .iter()
        .filter_map(|paper| Some((film.paper_label(paper)?, paper)))
        .collect();
    papers.sort_by_key(|(label, paper)| (*label, paper.name()));
    papers
}

fn list_title(title: &'static str) -> Element<'static, Message> {
    container(section_label(title)).padding([4, 12]).into()
}

/// One line of a list, with a check mark if it is `selected`.
fn entry(
    selected: bool,
    content: impl Into<Element<'static, Message>>,
    values: PrintOverrides,
) -> Element<'static, Message> {
    let check = selected.then(|| icon(Icon::Check).size(13));
    button(
        row![
            container(check).width(CHECK_WIDTH),
            container(content).width(Fill)
        ]
        .align_y(Center),
    )
    .padding([5, 8])
    .width(Fill)
    .style(button::text)
    .on_press(Message::Selected(values))
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn film(id: &str) -> &'static Film {
        Film::by_id(id).unwrap()
    }

    #[test]
    fn only_a_negative_film_has_the_print_section() {
        let settings = PrintSettings::default();
        for (id, expected) in [
            ("kodak_portra_400", true),
            ("kodak_doublex", true),
            ("fujifilm_velvia_100", false),
            ("kodak_trix", false),
        ] {
            let section = print_section(film(id), &settings);
            assert_eq!(section.is_some(), expected, "{id}");
        }
    }

    #[test]
    fn papers_start_with_the_recommended_one_and_follow_the_labels() {
        let papers = sorted_papers(film("kodak_portra_400"));
        let names: Vec<_> = papers.iter().map(|(label, p)| (*label, p.id())).collect();
        assert_eq!(
            names,
            [
                (PaperLabel::Recommended, "kodak_portra_endura"),
                (PaperLabel::BlackAndWhite, "kodak_2302"),
                (PaperLabel::Cinema, "kodak_2383"),
                (PaperLabel::Cinema, "kodak_2393"),
                (PaperLabel::MoreContrast, "kodak_ektacolor_edge"),
                (PaperLabel::MoreContrast, "kodak_endura_premier"),
                (PaperLabel::MoreContrast, "kodak_ultra_endura"),
                (PaperLabel::Similar, "fujifilm_crystal_archive_typeii"),
                (PaperLabel::Similar, "kodak_supra_endura"),
            ]
        );
    }

    #[test]
    fn double_x_warns_for_each_color_paper() {
        let papers = sorted_papers(film("kodak_doublex"));
        assert_eq!(papers[0].1.id(), "kodak_2302");
        let warnings = papers[1..].iter();
        assert_eq!(papers.len(), 9);
        assert!(
            warnings
                .map(|(label, _)| *label)
                .all(|label| label == PaperLabel::StrongColorCast)
        );
    }

    #[test]
    fn the_film_groups_hold_all_films() {
        let grouped = FILM_GROUPS.iter().flat_map(|(group, _)| {
            let films = films().iter();
            films.filter(move |film| film.group() == *group)
        });
        assert_eq!(grouped.count(), films().len());
    }

    #[test]
    fn a_selection_closes_the_list_and_gives_one_change() {
        let mut state = State::default();
        assert_eq!(state.update(Message::ListOpened(List::Films)), None);
        assert!(state.is_list_open());

        let values = set_values(&suggested_sets()[0]);
        let change = state.update(Message::Selected(values.clone()));

        assert_eq!(change, Some(Change::Set(values)));
        assert!(!state.is_list_open());
    }

    #[test]
    fn slider_values_are_on_full_steps_without_a_negative_zero() {
        let [exposure, ..] = &FILM_CONTROLS;
        assert!(exposure.snapped(-1e-7).is_sign_positive());
        assert!((exposure.snapped(0.349) - 0.35).abs() < 1e-6);
        for control in FILM_CONTROLS.iter().chain(&PRINT_CONTROLS) {
            let (min, max) = control.range;
            assert_eq!((control.snapped(min), control.snapped(max)), (min, max));
        }
    }

    #[test]
    fn each_control_reads_the_value_that_it_changes() {
        for control in FILM_CONTROLS.iter().chain(&PRINT_CONTROLS) {
            let mut session = inverso_project::SessionSettings::default();
            session = (control.change)(0.5).applied_to(&session);
            assert_eq!((control.value)(&session.print), 0.5, "{}", control.label);
        }
    }
}
