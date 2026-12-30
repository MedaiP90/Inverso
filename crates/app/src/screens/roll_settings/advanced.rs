//! "Advanced detection" section of the new roll dialog: the frame detection
//! parameters that a user can understand, as text fields. The other
//! parameters keep their default values.

use iced::widget::{button, column, row, text, text_input};
use iced::{Center, Element};
use inverso_engine::DetectParams;
use inverso_project::FilmType;

use super::Message;
use crate::theme::{Icon, MUTED, icon, icon_button, section_label, setting_row};

/// The film types that use a parameter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Films {
    All,
    Negatives,
    Slides,
}

impl Films {
    fn include(self, film: FilmType) -> bool {
        match self {
            Self::All => true,
            Self::Negatives => film != FilmType::E6,
            Self::Slides => film == FilmType::E6,
        }
    }
}

/// One detection parameter of the section. The field shows the stored value
/// times `scale` (100 for a percent); `min` and `max` are in shown units.
struct Param {
    label: &'static str,
    unit: &'static str,
    scale: f32,
    min: f32,
    max: f32,
    integer: bool,
    films: Films,
    get: fn(&DetectParams) -> f32,
    set: fn(&mut DetectParams, f32),
}

impl Param {
    fn shown(&self, params: &DetectParams) -> String {
        // Rounding removes the f32 noise of the scale, for example 40.000004.
        let value = ((self.get)(params) * self.scale * 1e4).round() / 1e4;
        value.to_string()
    }

    /// The stored value of `input`, or `None` if it is not a valid number.
    fn parse(&self, input: &str) -> Option<f32> {
        let value: f32 = input.trim().parse().ok()?;
        let valid =
            (self.min..=self.max).contains(&value) && (!self.integer || value.fract() == 0.0);
        valid.then_some(value / self.scale)
    }

    fn rule(&self) -> String {
        let kind = if self.integer {
            "whole number"
        } else {
            "number"
        };
        format!(
            "{} must be a {kind} from {} to {}.",
            self.label, self.min, self.max
        )
    }
}

const PARAMS: [Param; 9] = [
    Param {
        label: "Min edge gradient",
        unit: "density / px",
        scale: 1.0,
        min: 0.005,
        max: 0.1,
        integer: false,
        films: Films::All,
        get: |p| p.min_gradient,
        set: |p, v| p.min_gradient = v,
    },
    Param {
        label: "Rebate tolerance",
        unit: "density",
        scale: 1.0,
        min: 0.02,
        max: 0.3,
        integer: false,
        films: Films::All,
        get: |p| p.rebate_tolerance,
        set: |p, v| p.rebate_tolerance = v,
    },
    Param {
        label: "Backlight factor",
        unit: "× film base",
        scale: 1.0,
        min: 1.2,
        max: 10.0,
        integer: false,
        films: Films::Negatives,
        get: |p| p.backlight_factor,
        set: |p, v| p.backlight_factor = v,
    },
    Param {
        label: "Backlight factor",
        unit: "× highlights",
        scale: 1.0,
        min: 1.05,
        max: 5.0,
        integer: false,
        films: Films::Slides,
        get: |p| p.slide_backlight_factor,
        set: |p, v| p.slide_backlight_factor = v,
    },
    Param {
        label: "Holder separation",
        unit: "density",
        scale: 1.0,
        min: 0.05,
        max: 1.0,
        integer: false,
        films: Films::Slides,
        get: |p| p.holder_separation,
        set: |p, v| p.holder_separation = v,
    },
    Param {
        label: "Min inlier ratio",
        unit: "%",
        scale: 100.0,
        min: 10.0,
        max: 90.0,
        integer: false,
        films: Films::All,
        get: |p| p.min_inlier_ratio,
        set: |p, v| p.min_inlier_ratio = v,
    },
    Param {
        label: "Max rotation",
        unit: "°",
        scale: 1.0,
        min: 1.0,
        max: 15.0,
        integer: false,
        films: Films::All,
        get: |p| p.max_rotation_deg,
        set: |p, v| p.max_rotation_deg = v,
    },
    Param {
        label: "Aspect tolerance",
        unit: "%",
        scale: 100.0,
        min: 1.0,
        max: 20.0,
        integer: false,
        films: Films::All,
        get: |p| p.aspect_tolerance,
        set: |p, v| p.aspect_tolerance = v,
    },
    Param {
        label: "Scan lines per side",
        unit: "",
        scale: 1.0,
        min: 20.0,
        max: 1000.0,
        integer: true,
        films: Films::All,
        // The range check keeps the value a small whole number, so the casts are exact.
        get: |p| p.scan_lines_per_side as f32,
        set: |p, v| p.scan_lines_per_side = v as usize,
    },
];

/// The text of the advanced fields, as the user typed it.
#[derive(Debug)]
pub struct Advanced {
    open: bool,
    values: [String; PARAMS.len()],
}

impl Default for Advanced {
    fn default() -> Self {
        let defaults = DetectParams::default();
        Self {
            open: false,
            values: PARAMS.each_ref().map(|param| param.shown(&defaults)),
        }
    }
}

impl Advanced {
    pub fn toggle(&mut self) {
        self.open = !self.open;
    }

    pub fn set(&mut self, index: usize, value: String) {
        if let Some(field) = self.values.get_mut(index) {
            *field = value;
        }
    }

    /// Sets the default values; the section stays open or closed.
    pub fn reset(&mut self) {
        let open = self.open;
        *self = Self {
            open,
            ..Self::default()
        };
    }

    /// Writes the values of the parameters that `film` uses into `params`.
    /// `None` if one of them is not valid.
    pub fn apply(&self, film: FilmType, params: &mut DetectParams) -> Option<()> {
        for (param, input) in self.used(film) {
            (param.set)(params, param.parse(input)?);
        }
        Some(())
    }

    pub fn view(&self, film: FilmType) -> Element<'_, Message> {
        let chevron = if self.open {
            Icon::ChevronDown
        } else {
            Icon::ChevronRight
        };
        let header = button(
            row![icon(chevron), section_label("Advanced detection")]
                .spacing(6)
                .align_y(Center),
        )
        .style(button::text)
        .padding(0)
        .on_press(Message::ToggleAdvanced);
        let mut section = column![header].spacing(10);
        if self.open {
            for (index, (param, input)) in PARAMS.iter().zip(&self.values).enumerate() {
                if param.films.include(film) {
                    let input = text_input("", input)
                        .on_input(move |value| Message::AdvancedChanged(index, value))
                        .width(80);
                    section = section.push(setting_row(
                        param.label,
                        row![input, text(param.unit).color(MUTED)]
                            .spacing(8)
                            .align_y(Center),
                    ));
                }
            }
            section = section.push(icon_button(
                Icon::RotateCcw,
                "Reset to defaults",
                Some(Message::ResetAdvanced),
            ));
        }
        // The rules show also when the section is closed, so the reason for
        // a disabled "Analyze" button stays visible.
        for (param, input) in self.used(film) {
            if param.parse(input).is_none() {
                section = section.push(text(param.rule()).size(12).style(text::warning));
            }
        }
        section.into()
    }

    fn used(&self, film: FilmType) -> impl Iterator<Item = (&'static Param, &String)> {
        PARAMS
            .iter()
            .zip(&self.values)
            .filter(move |(param, _)| param.films.include(film))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn index_of(label: &str, films: Films) -> usize {
        PARAMS
            .iter()
            .position(|param| param.label == label && param.films == films)
            .unwrap()
    }

    #[test]
    fn default_fields_give_the_default_parameters() {
        let mut params = DetectParams::default();
        Advanced::default()
            .apply(FilmType::C41, &mut params)
            .unwrap();
        assert_eq!(params, DetectParams::default());
        Advanced::default()
            .apply(FilmType::E6, &mut params)
            .unwrap();
        assert_eq!(params, DetectParams::default());
    }

    #[test]
    fn percent_and_integer_fields_are_converted() {
        let mut advanced = Advanced::default();
        advanced.set(index_of("Min inlier ratio", Films::All), "30".into());
        advanced.set(index_of("Scan lines per side", Films::All), "150".into());
        let mut params = DetectParams::default();
        advanced.apply(FilmType::C41, &mut params).unwrap();
        assert!((params.min_inlier_ratio - 0.3).abs() < 1e-6);
        assert_eq!(params.scan_lines_per_side, 150);
    }

    #[test]
    fn invalid_field_of_the_film_blocks_the_parameters() {
        let mut advanced = Advanced::default();
        advanced.set(index_of("Scan lines per side", Films::All), "150.5".into());
        assert_eq!(
            advanced.apply(FilmType::C41, &mut DetectParams::default()),
            None
        );
    }

    #[test]
    fn slide_fields_do_not_apply_to_negatives() {
        let mut advanced = Advanced::default();
        advanced.set(index_of("Holder separation", Films::Slides), "x".into());
        let mut params = DetectParams::default();
        assert_eq!(advanced.apply(FilmType::Bw, &mut params), Some(()));
        assert_eq!(advanced.apply(FilmType::E6, &mut params), None);
    }

    #[test]
    fn reset_restores_the_defaults() {
        let mut advanced = Advanced::default();
        advanced.toggle();
        advanced.set(0, "x".into());
        advanced.reset();
        assert!(advanced.open);
        assert_eq!(
            advanced.apply(FilmType::C41, &mut DetectParams::default()),
            Some(())
        );
    }
}
