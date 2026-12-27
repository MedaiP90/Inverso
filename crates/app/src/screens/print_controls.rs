//! The film, the paper, and the sliders of a digital print, for a side panel.
//! The controls show the values of a session or of one photo and give changes.
//! The screen applies them.

use iced::widget::{
    button, column, container, pick_list, row, scrollable, slider, space, text, toggler,
};
use iced::{Center, Element, Fill};
use inverso_engine::{
    Film, FilmGroup, OutputPath, Paper, PaperLabel, PrintSettings, SuggestedSet,
    WHITE_BALANCE_RANGE, films, papers, suggested_sets,
};
use inverso_project::{FilmFormat, PrintOverrides, SessionSettings};

use crate::session_edit::PrintValue;
use crate::theme::{
    self, AMBER, Icon, MONO, MUTED, icon, section_header, section_label, small_icon_button,
    with_tip,
};

/// Step of the two exposure sliders in stops, as in the frame view.
const EXPOSURE_STEP: f32 = 0.05;
const WHITE_BALANCE_STEP: f32 = 0.01;
/// Step of the grain and the halation: 5%.
const EFFECT_STEP: f32 = 0.05;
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

/// The values that the controls show.
#[derive(Clone, Copy, Debug)]
pub enum Values<'a> {
    Session(&'a SessionSettings),
    /// The settings that print a photo, and the values that the photo itself
    /// has. All other values come from the session.
    Photo {
        settings: &'a SessionSettings,
        own: &'a PrintOverrides,
    },
}

impl<'a> Values<'a> {
    fn settings(self) -> &'a PrintSettings {
        &self.session_settings().print
    }

    fn film_format(self) -> FilmFormat {
        self.session_settings().film_format
    }

    fn session_settings(self) -> &'a SessionSettings {
        match self {
            Self::Session(settings) | Self::Photo { settings, .. } => settings,
        }
    }

    /// The photo has its own `value`. A session has none.
    fn is_own(self, value: PrintValue) -> bool {
        match self {
            Self::Session(_) => false,
            Self::Photo { own, .. } => value.is_in(own),
        }
    }

    /// The mark, "Apply to session", and the reset for `value` of a photo.
    /// `None` for a session.
    fn own_value_tools(self, value: PrintValue) -> Option<Element<'static, Message>> {
        if matches!(self, Self::Session(_)) {
            return None;
        }
        let is_own = self.is_own(value);
        let mark = is_own.then(|| {
            let mark = icon(Icon::SlidersHorizontal).size(12).color(AMBER);
            with_tip(mark, "This photo has its own value")
        });
        let tools = row![
            mark,
            small_icon_button(
                Icon::Layers,
                "Apply to session",
                is_own.then_some(Message::AppliedToSession(value)),
            ),
            small_icon_button(
                Icon::RotateCcw,
                "Use the session value",
                is_own.then_some(Message::Cleared(value)),
            ),
        ]
        .spacing(4)
        .align_y(Center);
        Some(tools.into())
    }
}

/// How a number shows on screen.
#[derive(Clone, Copy, Debug)]
enum Unit {
    /// A change up or down, with this number of digits after the decimal point.
    Signed { decimals: usize },
    /// A part of a normal amount.
    Percent,
}

/// A slider for one number of the print settings.
struct Control {
    kind: PrintValue,
    label: &'static str,
    range: (f32, f32),
    step: f32,
    default: f32,
    unit: Unit,
    value: fn(&PrintSettings) -> f32,
    change: fn(f32) -> PrintOverrides,
}

const FILM_CONTROLS: [Control; 3] = [
    Control {
        kind: PrintValue::Exposure,
        label: "Exposure (EV)",
        range: PrintSettings::EXPOSURE_RANGE,
        step: EXPOSURE_STEP,
        default: 0.0,
        unit: Unit::Signed { decimals: 2 },
        value: |settings| settings.exposure,
        change: |value| PrintOverrides {
            exposure: Some(value),
            ..PrintOverrides::default()
        },
    },
    Control {
        kind: PrintValue::Temperature,
        label: "Temperature",
        range: WHITE_BALANCE_RANGE,
        step: WHITE_BALANCE_STEP,
        default: 0.0,
        unit: Unit::Signed { decimals: 2 },
        value: |settings| settings.temperature,
        change: |value| PrintOverrides {
            temperature: Some(value),
            ..PrintOverrides::default()
        },
    },
    Control {
        kind: PrintValue::Tint,
        label: "Tint",
        range: WHITE_BALANCE_RANGE,
        step: WHITE_BALANCE_STEP,
        default: 0.0,
        unit: Unit::Signed { decimals: 2 },
        value: |settings| settings.tint,
        change: |value| PrintOverrides {
            tint: Some(value),
            ..PrintOverrides::default()
        },
    },
];

const PRINT_CONTROLS: [Control; 3] = [
    Control {
        kind: PrintValue::PrintExposure,
        label: "Print exposure (EV)",
        range: PrintSettings::PRINT_EXPOSURE_RANGE,
        step: EXPOSURE_STEP,
        default: 0.0,
        unit: Unit::Signed { decimals: 2 },
        value: |settings| settings.print_exposure,
        change: |value| PrintOverrides {
            print_exposure: Some(value),
            ..PrintOverrides::default()
        },
    },
    Control {
        kind: PrintValue::FilterMagenta,
        label: "Magenta filter (CC)",
        range: PrintSettings::FILTER_RANGE,
        step: PrintSettings::FILTER_STEP,
        default: 0.0,
        unit: Unit::Signed { decimals: 0 },
        value: |settings| settings.filter_magenta,
        change: |value| PrintOverrides {
            filter_magenta: Some(value),
            ..PrintOverrides::default()
        },
    },
    Control {
        kind: PrintValue::FilterYellow,
        label: "Yellow filter (CC)",
        range: PrintSettings::FILTER_RANGE,
        step: PrintSettings::FILTER_STEP,
        default: 0.0,
        unit: Unit::Signed { decimals: 0 },
        value: |settings| settings.filter_yellow,
        change: |value| PrintOverrides {
            filter_yellow: Some(value),
            ..PrintOverrides::default()
        },
    },
];

/// The amounts of the effects of the film. The preview does not show them.
const EFFECT_CONTROLS: [Control; 2] = [
    Control {
        kind: PrintValue::Grain,
        label: "Grain",
        range: PrintSettings::EFFECT_RANGE,
        step: EFFECT_STEP,
        default: 1.0,
        unit: Unit::Percent,
        value: |settings| settings.grain,
        change: |value| PrintOverrides {
            grain: Some(value),
            ..PrintOverrides::default()
        },
    },
    Control {
        kind: PrintValue::Halation,
        label: "Halation",
        range: PrintSettings::EFFECT_RANGE,
        step: EFFECT_STEP,
        default: 1.0,
        unit: Unit::Percent,
        value: |settings| settings.halation,
        change: |value| PrintOverrides {
            halation: Some(value),
            ..PrintOverrides::default()
        },
    },
];

impl Control {
    fn view(&'static self, values: Values<'_>) -> Element<'static, Message> {
        let value = (self.value)(values.settings());
        let (min, max) = self.range;
        let tools = values.own_value_tools(self.kind).unwrap_or_else(|| {
            let reset =
                (value != self.default).then(|| Message::Selected((self.change)(self.default)));
            small_icon_button(Icon::RotateCcw, "Reset", reset)
        });
        let header = row![
            text(self.label).size(12),
            space().width(Fill),
            text(self.value_text(value)).font(MONO).size(12),
            tools,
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

    fn value_text(&self, value: f32) -> String {
        match self.unit {
            Unit::Signed { decimals } => format!("{value:+.decimals$}"),
            Unit::Percent => format!("{:.0}%", value * 100.0),
        }
    }

    /// The value of this control in `values`, as text with its label.
    fn applied(&self, values: Values<'_>) -> Applied {
        let value = (self.value)(values.settings());
        Applied {
            text: format!("{} {}", self.label, self.value_text(value)),
            is_own: values.is_own(self.kind),
        }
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
    /// The photo must use the session value again.
    Cleared(PrintValue),
    /// The session must get this value of the photo.
    AppliedToSession(PrintValue),
}

/// What the user changed.
#[derive(Debug, PartialEq)]
pub enum Change {
    /// Set these values as one undo step.
    Set(PrintOverrides),
    /// One step of a drag of these values.
    Drag(PrintOverrides),
    DragEnd,
    /// Clear this value of the photo.
    Clear(PrintValue),
    /// Move this value of the photo to the session.
    ApplyToSession(PrintValue),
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
            Message::Cleared(value) => return Some(Change::Clear(value)),
            Message::AppliedToSession(value) => return Some(Change::ApplyToSession(value)),
        }
        None
    }

    /// The film list or the paper list is open.
    pub fn is_list_open(&self) -> bool {
        self.list.is_some()
    }

    /// The controls with `values`, or the open list, for a panel without other
    /// content.
    pub fn view(&self, values: Values<'_>) -> Element<'_, Message> {
        self.open_list(values).unwrap_or_else(|| {
            scrollable(container(sections(values)).padding(PANEL_PADDING)).into()
        })
    }

    /// The open list, which replaces all other content of the panel.
    pub fn open_list(&self, values: Values<'_>) -> Option<Element<'static, Message>> {
        let settings = values.settings();
        let film = Film::by_id(&settings.film).ok()?;
        match (self.list?, film.output_path()) {
            (List::Films, _) => Some(list_view("Film", film_list(film))),
            (List::Papers, OutputPath::Print { default_paper }) => {
                let paper = selected_paper(settings, default_paper);
                Some(list_view("Paper", paper_list(film, paper)))
            }
            // An undo can bring back a positive film while the paper list is open.
            (List::Papers, OutputPath::DirectScan) => None,
        }
    }
}

/// A profile or an adjustment that makes a print, as text.
#[derive(Clone, Debug, PartialEq)]
pub struct Applied {
    pub text: String,
    /// The value belongs to the photo and not to the session.
    pub is_own: bool,
}

/// The film and the paper of `values`, each with its label. A positive film has
/// no paper.
pub fn profiles(values: Values<'_>) -> Vec<(&'static str, Applied)> {
    let settings = values.settings();
    // The project file is checked on load, so the film is known.
    let Ok(film) = Film::by_id(&settings.film) else {
        return Vec::new();
    };
    let applied = |name: &str, value| Applied {
        text: name.to_owned(),
        is_own: values.is_own(value),
    };
    let mut profiles = vec![("Film", applied(film.name(), PrintValue::Film))];
    if let OutputPath::Print { default_paper } = film.output_path() {
        let paper = selected_paper(settings, default_paper);
        profiles.push(("Paper", applied(paper.name(), PrintValue::Paper)));
    }
    profiles
}

/// The adjustments that change the print of `values`, in the order of the
/// controls. A default value shows only if the photo has it in place of the
/// session value. The film format and the amounts of the effects always show,
/// or "No effects" if the print has none.
pub fn adjustments(values: Values<'_>) -> Vec<Applied> {
    let settings = values.settings();
    let film = Film::by_id(&settings.film);
    let is_printed = film.is_ok_and(|film| matches!(film.output_path(), OutputPath::Print { .. }));
    let print_controls: &[Control] = if is_printed { &PRINT_CONTROLS } else { &[] };
    let controls = FILM_CONTROLS.iter().chain(print_controls);
    let mut adjustments: Vec<Applied> = controls
        .filter(|control| {
            (control.value)(settings) != control.default || values.is_own(control.kind)
        })
        .map(|control| control.applied(values))
        .collect();
    if !settings.effects {
        adjustments.push(Applied {
            text: "No effects".to_owned(),
            is_own: values.is_own(PrintValue::Effects),
        });
        return adjustments;
    }
    adjustments.push(Applied {
        text: format!("Format {}", values.film_format()),
        is_own: values.is_own(PrintValue::FilmFormat),
    });
    adjustments.extend(
        EFFECT_CONTROLS
            .iter()
            .map(|control| control.applied(values)),
    );
    adjustments
}

/// The film section, the print section for a negative film, and the effects.
/// The effects are last, so the print view can put its button under them.
pub fn sections(values: Values<'_>) -> Element<'static, Message> {
    // The project file is checked on load, so the film is known.
    let Ok(film) = Film::by_id(&values.settings().film) else {
        return space().into();
    };
    column![
        film_section(film, values),
        print_section(film, values).map(|print| column![theme::rule(), print].spacing(16)),
        theme::rule(),
        effects_section(values),
    ]
    .spacing(16)
    .into()
}

fn film_section(film: &'static Film, values: Values<'_>) -> Element<'static, Message> {
    column![
        section_header("Film", values.own_value_tools(PrintValue::Film)),
        list_button(film.name(), List::Films),
        controls(&FILM_CONTROLS, values),
    ]
    .spacing(12)
    .into()
}

/// The paper and the print controls. `None` for a positive film, which has no
/// print.
fn print_section(film: &'static Film, values: Values<'_>) -> Option<Element<'static, Message>> {
    let OutputPath::Print { default_paper } = film.output_path() else {
        return None;
    };
    let paper = selected_paper(values.settings(), default_paper);
    let label = film.paper_label(paper).map(paper_label);
    let section = column![
        section_header("Print", values.own_value_tools(PrintValue::Paper)),
        column![list_button(paper.name(), List::Papers), label].spacing(4),
        controls(&PRINT_CONTROLS, values),
    ]
    .spacing(12);
    Some(section.into())
}

/// The switch for all effects. If it is on, also the size of the film and the
/// amounts of the effects, because they change nothing without the effects.
fn effects_section(values: Values<'_>) -> Element<'static, Message> {
    let is_on = values.settings().effects;
    let switch = toggler(is_on)
        .label("Film and paper effects")
        .text_size(12)
        .width(Fill)
        .on_toggle(|effects| {
            Message::Selected(PrintOverrides {
                effects: Some(effects),
                ..PrintOverrides::default()
            })
        });
    column![
        section_label("Effects"),
        row![switch, values.own_value_tools(PrintValue::Effects)]
            .spacing(6)
            .align_y(Center),
        is_on.then(|| effect_amounts(values)),
    ]
    .spacing(12)
    .into()
}

fn effect_amounts(values: Values<'_>) -> Element<'static, Message> {
    let format = pick_list(FilmFormat::ALL, Some(values.film_format()), |format| {
        Message::Selected(PrintOverrides {
            film_format: Some(format),
            ..PrintOverrides::default()
        })
    });
    column![
        text("Visible in \"Preview effects\" and in the export")
            .size(11)
            .color(MUTED),
        row![
            text("Film format").size(12).width(Fill),
            format.text_size(13),
            values.own_value_tools(PrintValue::FilmFormat),
        ]
        .spacing(6)
        .align_y(Center),
        controls(&EFFECT_CONTROLS, values),
    ]
    .spacing(12)
    .into()
}

fn controls(controls: &'static [Control], values: Values<'_>) -> Element<'static, Message> {
    column(controls.iter().map(|control| control.view(values)))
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
    use inverso_project::{PrintSession, SessionPhoto};

    use super::*;

    fn film(id: &str) -> &'static Film {
        Film::by_id(id).unwrap()
    }

    fn all_controls() -> impl Iterator<Item = &'static Control> {
        let print = FILM_CONTROLS.iter().chain(&PRINT_CONTROLS);
        print.chain(&EFFECT_CONTROLS)
    }

    #[test]
    fn the_defaults_of_the_controls_are_those_of_the_settings() {
        for control in all_controls() {
            let value = (control.value)(&PrintSettings::default());
            assert_eq!(control.default, value, "{}", control.label);
        }
    }

    #[test]
    fn only_a_negative_film_has_the_print_section() {
        let settings = SessionSettings::default();
        for (id, expected) in [
            ("kodak_portra_400", true),
            ("kodak_doublex", true),
            ("fujifilm_velvia_100", false),
            ("kodak_trix", false),
        ] {
            let section = print_section(film(id), Values::Session(&settings));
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
        for control in all_controls() {
            let (min, max) = control.range;
            assert_eq!((control.snapped(min), control.snapped(max)), (min, max));
            assert_eq!(control.snapped(control.default), control.default);
        }
    }

    #[test]
    fn each_control_reads_the_value_that_it_changes() {
        for control in all_controls() {
            let session = (control.change)(0.5).applied_to(&SessionSettings::default());
            assert_eq!((control.value)(&session.print), 0.5, "{}", control.label);
            assert!(
                control.kind.is_in(&(control.change)(0.5)),
                "{}",
                control.label
            );
        }
    }

    #[test]
    fn the_applied_values_are_those_of_the_photo_and_the_session() {
        let mut session = PrintSession::new("engine 1", vec![SessionPhoto::new("/a.raf")]);
        session.settings.print.exposure = 0.5;
        session.settings.print.tint = 0.2;
        session.photos[0].overrides = PrintOverrides {
            film: Some("kodak_gold_200".to_owned()),
            tint: Some(0.0),
            filter_yellow: Some(-5.0),
            film_format: Some(FilmFormat::Mm66),
            halation: Some(1.5),
            ..PrintOverrides::default()
        };
        let photo = &session.photos[0];
        let settings = session.effective_settings(photo);
        let values = Values::Photo {
            settings: &settings,
            own: &photo.overrides,
        };

        let marked = |applied: Applied| (applied.text, applied.is_own);
        let profiles = profiles(values).into_iter();
        let own: Vec<_> = profiles
            .map(|(label, value)| (label, value.is_own))
            .collect();
        assert_eq!(own, [("Film", true), ("Paper", false)]);
        let applied: Vec<_> = adjustments(values).into_iter().map(marked).collect();
        let expected = [
            ("Exposure (EV) +0.50", false),
            ("Tint +0.00", true),
            ("Yellow filter (CC) -5", true),
            ("Format 6x6", true),
            ("Grain 100%", false),
            ("Halation 150%", true),
        ];
        assert_eq!(applied, expected.map(|(text, own)| (text.to_owned(), own)));
    }

    #[test]
    fn a_print_without_effects_shows_no_amounts() {
        let own = PrintOverrides {
            effects: Some(false),
            grain: Some(1.5),
            ..PrintOverrides::default()
        };
        let settings = own.applied_to(&SessionSettings::default());
        let values = Values::Photo {
            settings: &settings,
            own: &own,
        };

        let expected = Applied {
            text: "No effects".to_owned(),
            is_own: true,
        };
        assert_eq!(adjustments(values), [expected]);
    }

    #[test]
    fn a_positive_film_has_no_paper_and_no_print_adjustments() {
        let slide = films()
            .iter()
            .find(|film| film.output_path() == OutputPath::DirectScan);
        let settings = SessionSettings {
            print: PrintSettings {
                film: slide.unwrap().id().to_owned(),
                print_exposure: 1.0,
                ..PrintSettings::default()
            },
            ..SessionSettings::default()
        };
        let values = Values::Session(&settings);
        assert_eq!(profiles(values).len(), 1);
        assert_eq!(
            adjustments(values).len(),
            3,
            "only the format and the effects"
        );
    }
}
