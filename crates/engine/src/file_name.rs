//! File name templates of the export, for example `{roll}_{number:02}_{film}`.

use std::collections::HashSet;
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// Characters that Windows, macOS, or Linux do not accept in a file name.
const FORBIDDEN: [char; 9] = ['<', '>', ':', '"', '/', '\\', '|', '?', '*'];

/// Names that Windows keeps for devices, also with an extension.
const RESERVED: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// A parsed file name template. Text outside braces stays as it is; each
/// `{name}` is replaced by a value of the frame (see [`Placeholder`]).
/// `{number}` can have a minimum width with zeros, for example `{number:02}`.
///
/// Files keep the template text, so it can be read again.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct FileNameTemplate {
    text: String,
    parts: Vec<Part>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Part {
    Text(String),
    Value(Placeholder),
}

/// The values that a template can use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Placeholder {
    Roll,
    /// Frame number with a minimum width, filled with zeros.
    Number {
        width: usize,
    },
    Film,
    Iso,
    Camera,
    Date,
    Original,
}

/// Error of a template that cannot be parsed. `position` is the 1-based
/// character position of the problem in the template.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum TemplateError {
    #[error(
        "unknown placeholder {{{name}}} at position {position}: use roll, number, film, iso, camera, date, or original"
    )]
    UnknownPlaceholder { name: String, position: usize },
    #[error(
        "invalid format \"{format}\" at position {position}: only {{number}} has a format, for example {{number:02}}"
    )]
    InvalidFormat { format: String, position: usize },
    #[error("'{{' at position {position} has no '}}'")]
    Unclosed { position: usize },
    #[error("'}}' at position {position} has no '{{'")]
    UnexpectedClose { position: usize },
    #[error("the template is empty")]
    Empty,
}

impl FileNameTemplate {
    /// Gives the file name of a frame, without extension, safe on all three
    /// operating systems (see [`sanitize`]). A name that is empty after
    /// the replacement is the name of the scan.
    pub fn render(&self, values: &FileNameValues) -> String {
        let name: String = self
            .parts
            .iter()
            .map(|part| match part {
                Part::Text(text) => text.clone(),
                Part::Value(placeholder) => values.text(*placeholder),
            })
            .collect();
        let name = sanitize(&name);
        if name.is_empty() {
            sanitize(&values.original)
        } else {
            name
        }
    }
}

impl Default for FileNameTemplate {
    /// The name of the scan file.
    fn default() -> Self {
        "{original}".parse().expect("the default template is valid")
    }
}

impl FromStr for FileNameTemplate {
    type Err = TemplateError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if text.trim().is_empty() {
            return Err(TemplateError::Empty);
        }
        let chars: Vec<char> = text.chars().collect();
        let mut parts = Vec::new();
        let mut literal = String::new();
        let mut index = 0;
        while index < chars.len() {
            let position = index + 1;
            match chars[index] {
                '{' => {
                    let rest = &chars[position..];
                    let end = rest
                        .iter()
                        .position(|&c| c == '}')
                        .filter(|&end| !rest[..end].contains(&'{'))
                        .ok_or(TemplateError::Unclosed { position })?;
                    if !literal.is_empty() {
                        parts.push(Part::Text(std::mem::take(&mut literal)));
                    }
                    let inner: String = rest[..end].iter().collect();
                    parts.push(Part::Value(placeholder(&inner, position)?));
                    index += end + 2;
                    continue;
                }
                '}' => return Err(TemplateError::UnexpectedClose { position }),
                other => literal.push(other),
            }
            index += 1;
        }
        if !literal.is_empty() {
            parts.push(Part::Text(literal));
        }
        Ok(Self {
            text: text.to_owned(),
            parts,
        })
    }
}

impl TryFrom<String> for FileNameTemplate {
    type Error = TemplateError;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        text.parse()
    }
}

impl From<FileNameTemplate> for String {
    fn from(template: FileNameTemplate) -> Self {
        template.text
    }
}

impl fmt::Display for FileNameTemplate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

/// The placeholder of the text between braces at `position`.
fn placeholder(inner: &str, position: usize) -> Result<Placeholder, TemplateError> {
    let (name, format) = match inner.split_once(':') {
        Some((name, format)) => (name.trim(), Some(format)),
        None => (inner.trim(), None),
    };
    let simple = match name {
        "roll" => Placeholder::Roll,
        "number" => {
            let width = match format {
                None => 0,
                Some(format) => {
                    number_width(format).ok_or_else(|| TemplateError::InvalidFormat {
                        format: format.to_owned(),
                        position,
                    })?
                }
            };
            return Ok(Placeholder::Number { width });
        }
        "film" => Placeholder::Film,
        "iso" => Placeholder::Iso,
        "camera" => Placeholder::Camera,
        "date" => Placeholder::Date,
        "original" => Placeholder::Original,
        _ => {
            return Err(TemplateError::UnknownPlaceholder {
                name: name.to_owned(),
                position,
            });
        }
    };
    match format {
        None => Ok(simple),
        Some(format) => Err(TemplateError::InvalidFormat {
            format: format.to_owned(),
            position,
        }),
    }
}

/// The width of a number format such as `02` or `3`; at most 9 digits.
fn number_width(format: &str) -> Option<usize> {
    let digits = format.strip_prefix('0').unwrap_or(format);
    let width = digits.parse().ok()?;
    (digits.chars().all(|c| c.is_ascii_digit()) && width <= 9).then_some(width)
}

/// The values of one frame for [`FileNameTemplate::render`]. Empty texts
/// and missing values give empty text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileNameValues {
    pub roll: String,
    pub number: u32,
    pub film: String,
    pub iso: Option<u32>,
    /// Camera that took the photos, for example "Nikon F3".
    pub camera: String,
    /// Date as `YYYY-MM-DD`.
    pub date: String,
    /// File name of the scan without extension.
    pub original: String,
}

impl FileNameValues {
    fn text(&self, placeholder: Placeholder) -> String {
        match placeholder {
            Placeholder::Roll => self.roll.clone(),
            Placeholder::Number { width } => format!("{:0width$}", self.number),
            Placeholder::Film => self.film.clone(),
            Placeholder::Iso => self.iso.map(|iso| iso.to_string()).unwrap_or_default(),
            Placeholder::Camera => self.camera.clone(),
            Placeholder::Date => self.date.clone(),
            Placeholder::Original => self.original.clone(),
        }
    }
}

/// Makes `name` safe as a file name on Windows, macOS, and Linux: forbidden
/// and control characters become `_`, outer spaces and end dots are
/// removed, and a reserved Windows device name gets a `_` in front.
pub fn sanitize(name: &str) -> String {
    let replaced: String = name
        .chars()
        .map(|c| {
            if c.is_control() || FORBIDDEN.contains(&c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = replaced.trim().trim_end_matches(['.', ' ']);
    // Windows also refuses "CON.tif", so the part before the first dot counts.
    let stem = trimmed.split('.').next().unwrap_or_default().trim_end();
    if RESERVED
        .iter()
        .any(|reserved| stem.eq_ignore_ascii_case(reserved))
    {
        format!("_{trimmed}")
    } else {
        trimmed.to_owned()
    }
}

/// Makes each name unique: a name that comes again gets `_2`, `_3`, and so
/// on. The names are compared without case, because Windows and macOS do
/// not tell `A.tif` from `a.tif`.
pub fn unique_names(names: Vec<String>) -> Vec<String> {
    let mut used = HashSet::new();
    names
        .into_iter()
        .map(|name| {
            let mut candidate = name.clone();
            let mut suffix = 2;
            while !used.insert(candidate.to_lowercase()) {
                candidate = format!("{name}_{suffix}");
                suffix += 1;
            }
            candidate
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values() -> FileNameValues {
        FileNameValues {
            roll: "Trieste".into(),
            number: 7,
            film: "Kodak Portra 400".into(),
            iso: Some(400),
            camera: "Nikon F3".into(),
            date: "2026-12-18".into(),
            original: "DSCF0007".into(),
        }
    }

    fn render(template: &str) -> String {
        template
            .parse::<FileNameTemplate>()
            .unwrap()
            .render(&values())
    }

    #[test]
    fn renders_every_placeholder() {
        assert_eq!(
            render("{roll}_{number:02}_{film}"),
            "Trieste_07_Kodak Portra 400"
        );
        assert_eq!(
            render("{number:03}-{iso}-{camera}-{date}-{original}"),
            "007-400-Nikon F3-2026-12-18-DSCF0007"
        );
        assert_eq!(render("{number}"), "7");
        assert_eq!(render("frame"), "frame");
    }

    #[test]
    fn missing_values_give_empty_text_and_an_empty_name_gives_the_scan_name() {
        let values = FileNameValues {
            original: "scan".into(),
            ..FileNameValues::default()
        };
        let template: FileNameTemplate = "{film}{iso}".parse().unwrap();
        assert_eq!(template.render(&values), "scan");
    }

    #[test]
    fn parse_errors_give_the_position() {
        let error = |text: &str| text.parse::<FileNameTemplate>().unwrap_err();
        assert_eq!(
            error("ab{lens}"),
            TemplateError::UnknownPlaceholder {
                name: "lens".into(),
                position: 3
            }
        );
        assert_eq!(
            error("{roll:02}"),
            TemplateError::InvalidFormat {
                format: "02".into(),
                position: 1
            }
        );
        assert_eq!(
            error("{number:x}"),
            TemplateError::InvalidFormat {
                format: "x".into(),
                position: 1
            }
        );
        assert_eq!(error("x_{roll"), TemplateError::Unclosed { position: 3 });
        assert_eq!(error("{ro{ll}"), TemplateError::Unclosed { position: 1 });
        assert_eq!(
            error("roll}"),
            TemplateError::UnexpectedClose { position: 5 }
        );
        assert_eq!(error("  "), TemplateError::Empty);
    }

    #[test]
    fn template_text_round_trips() {
        let template: FileNameTemplate = "{roll}_{number:02}".parse().unwrap();
        assert_eq!(String::from(template.clone()), "{roll}_{number:02}");
        assert_eq!(template.to_string(), "{roll}_{number:02}");
    }

    #[test]
    fn sanitize_removes_forbidden_characters_and_end_dots() {
        assert_eq!(sanitize("a/b\\c:d*e?f\"g<h>i|j"), "a_b_c_d_e_f_g_h_i_j");
        assert_eq!(sanitize("tab\there"), "tab_here");
        assert_eq!(sanitize("  name. . "), "name");
    }

    #[test]
    fn sanitize_protects_windows_reserved_names() {
        assert_eq!(sanitize("CON"), "_CON");
        assert_eq!(sanitize("nul"), "_nul");
        assert_eq!(sanitize("com1.x"), "_com1.x");
        assert_eq!(sanitize("LPT9 "), "_LPT9");
        assert_eq!(sanitize("CONSOLE"), "CONSOLE");
        assert_eq!(sanitize("COM10"), "COM10");
    }

    #[test]
    fn repeated_names_get_a_suffix() {
        let names = vec!["a".into(), "b".into(), "A".into(), "a".into(), "a_2".into()];
        assert_eq!(unique_names(names), ["a", "b", "A_2", "a_3", "a_2_2"]);
    }
}
