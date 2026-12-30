//! A session of digital prints: photos, and how they are printed.

use std::path::PathBuf;

use inverso_core::{NormRect, PrintSettings, WHITE_BALANCE_RANGE};
use serde::{Deserialize, Serialize};

use crate::fringe_removal::finite_or;
use crate::roll::{FilmFormat, MAX_ROTATION_DEGREES, Orientation, is_default, is_false, is_zero};

/// How far a crop can go past the photo, as a part of its size. A long and
/// thin crop that is turned to fit in the photo is a little longer than the
/// photo before the turn: 1 / cos(10°) = 1.015.
const CROP_MARGIN: f32 = 0.02;

/// The settings that all photos of a session share.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionSettings {
    #[serde(flatten)]
    pub print: PrintSettings,
    /// Size of the simulated film. It sets the size of the grain and the
    /// halation.
    #[serde(default)]
    pub film_format: FilmFormat,
}

impl SessionSettings {
    /// The settings with each number inside its range. A number that is not
    /// finite becomes the default.
    pub(crate) fn limited(self) -> Self {
        PrintOverrides::from(self)
            .limited()
            .applied_to(&Self::default())
    }
}

/// Changes of one photo. Each value replaces the session value; `None` uses
/// the session value.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PrintOverrides {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub film: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paper: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub film_format: Option<FilmFormat>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exposure: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tint: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub print_exposure: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter_magenta: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter_yellow: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effects: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grain: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub halation: Option<f32>,
}

impl PrintOverrides {
    /// Returns `true` if the photo uses only the session values.
    pub fn is_empty(&self) -> bool {
        is_default(self)
    }

    /// The changes with each number inside its range. A number that is not
    /// finite is removed, so the photo uses the session value.
    pub(crate) fn limited(self) -> Self {
        let limit = |value: Option<f32>, (min, max): (f32, f32)| {
            value
                .filter(|value| value.is_finite())
                .map(|value| value.clamp(min, max))
        };
        Self {
            film: self.film,
            paper: self.paper,
            film_format: self.film_format,
            exposure: limit(self.exposure, PrintSettings::EXPOSURE_RANGE),
            temperature: limit(self.temperature, WHITE_BALANCE_RANGE),
            tint: limit(self.tint, WHITE_BALANCE_RANGE),
            print_exposure: limit(self.print_exposure, PrintSettings::PRINT_EXPOSURE_RANGE),
            filter_magenta: limit(self.filter_magenta, PrintSettings::FILTER_RANGE),
            filter_yellow: limit(self.filter_yellow, PrintSettings::FILTER_RANGE),
            effects: self.effects,
            grain: limit(self.grain, PrintSettings::EFFECT_RANGE),
            halation: limit(self.halation, PrintSettings::EFFECT_RANGE),
        }
    }

    /// `settings` with these changes.
    pub fn applied_to(&self, settings: &SessionSettings) -> SessionSettings {
        let print = &settings.print;
        SessionSettings {
            print: PrintSettings {
                film: self.film.as_ref().unwrap_or(&print.film).clone(),
                paper: self.paper.as_ref().or(print.paper.as_ref()).cloned(),
                exposure: self.exposure.unwrap_or(print.exposure),
                temperature: self.temperature.unwrap_or(print.temperature),
                tint: self.tint.unwrap_or(print.tint),
                print_exposure: self.print_exposure.unwrap_or(print.print_exposure),
                filter_magenta: self.filter_magenta.unwrap_or(print.filter_magenta),
                filter_yellow: self.filter_yellow.unwrap_or(print.filter_yellow),
                effects: self.effects.unwrap_or(print.effects),
                grain: self.grain.unwrap_or(print.grain),
                halation: self.halation.unwrap_or(print.halation),
            },
            film_format: self.film_format.unwrap_or(settings.film_format),
        }
    }
}

impl From<SessionSettings> for PrintOverrides {
    /// Changes that set each value of `settings`.
    fn from(settings: SessionSettings) -> Self {
        let SessionSettings { print, film_format } = settings;
        Self {
            film: Some(print.film),
            paper: print.paper,
            film_format: Some(film_format),
            exposure: Some(print.exposure),
            temperature: Some(print.temperature),
            tint: Some(print.tint),
            print_exposure: Some(print.print_exposure),
            filter_magenta: Some(print.filter_magenta),
            filter_yellow: Some(print.filter_yellow),
            effects: Some(print.effects),
            grain: Some(print.grain),
            halation: Some(print.halation),
        }
    }
}

/// Crop and turn of one photo. The session has no value for them. The order
/// is: crop with its rotation, mirror, orientation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PhotoGeometry {
    /// Fine rotation of the crop in degrees, positive = clockwise.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub rotation: f32,
    /// Horizontal mirror of the cropped photo, before the orientation.
    #[serde(default, skip_serializing_if = "is_false")]
    pub mirror: bool,
    #[serde(default, skip_serializing_if = "is_default")]
    pub orientation: Orientation,
    /// Crop in normalized coordinates of the photo before the rotation. The
    /// photo is already upright, as its EXIF orientation says. `None` is the
    /// full photo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crop: Option<NormRect>,
}

impl PhotoGeometry {
    /// The geometry with each number inside its range. A rotation that is not
    /// finite becomes zero, and a crop that is not valid is removed.
    pub(crate) fn limited(self) -> Self {
        Self {
            rotation: finite_or(self.rotation, 0.0)
                .clamp(-MAX_ROTATION_DEGREES, MAX_ROTATION_DEGREES),
            crop: self.crop.and_then(limited_crop),
            ..self
        }
    }
}

/// The part of `crop` on the photo, or `None` if the crop has no area or a
/// number that is not finite.
fn limited_crop(crop: NormRect) -> Option<NormRect> {
    let NormRect {
        x,
        y,
        width,
        height,
    } = crop;
    let is_finite = [x, y, width, height].iter().all(|value| value.is_finite());
    if !is_finite || width <= 0.0 || height <= 0.0 {
        return None;
    }
    let x = x.clamp(-CROP_MARGIN, 1.0);
    let y = y.clamp(-CROP_MARGIN, 1.0);
    Some(NormRect {
        x,
        y,
        width: width.min(1.0 + CROP_MARGIN - x),
        height: height.min(1.0 + CROP_MARGIN - y),
    })
}

/// One photo of a session.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SessionPhoto {
    /// Path of the photo. The session file stores it relative to itself.
    pub path: PathBuf,
    #[serde(flatten)]
    pub geometry: PhotoGeometry,
    #[serde(
        default,
        rename = "print",
        skip_serializing_if = "PrintOverrides::is_empty"
    )]
    pub overrides: PrintOverrides,
}

impl SessionPhoto {
    /// Makes a photo without changes.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            geometry: PhotoGeometry::default(),
            overrides: PrintOverrides::default(),
        }
    }
}

/// Digital photos that are printed together, and their settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PrintSession {
    /// Name and version of the simulation engine. Another version can give
    /// other colors.
    pub engine: String,
    #[serde(rename = "print")]
    pub settings: SessionSettings,
    /// The last export settings and output folder, as a raw table for the
    /// same reason as in [`Roll`](crate::Roll).
    #[serde(default, rename = "export", skip_serializing_if = "Option::is_none")]
    pub last_export: Option<toml::Table>,
    #[serde(default)]
    pub photos: Vec<SessionPhoto>,
}

impl PrintSession {
    /// Makes a session with default settings for the engine version `engine`.
    pub fn new(engine: impl Into<String>, photos: Vec<SessionPhoto>) -> Self {
        Self {
            engine: engine.into(),
            settings: SessionSettings::default(),
            last_export: None,
            photos,
        }
    }

    /// The settings that print `photo`: its changes, and the session values
    /// for all others.
    ///
    /// A photo with its own film keeps the paper of the session. If the
    /// session has no paper, the result has none too, which is the
    /// recommended paper of the film of the photo.
    pub fn effective_settings(&self, photo: &SessionPhoto) -> SessionSettings {
        photo.overrides.applied_to(&self.settings)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Changes of all values, each different from the default.
    pub(crate) fn all_overrides() -> PrintOverrides {
        PrintOverrides {
            film: Some("kodak_ektar_100".into()),
            paper: Some("kodak_2393".into()),
            film_format: Some(FilmFormat::Mm67),
            exposure: Some(0.5),
            temperature: Some(0.1),
            tint: Some(-0.1),
            print_exposure: Some(-0.25),
            filter_magenta: Some(5.0),
            filter_yellow: Some(-7.0),
            effects: Some(false),
            grain: Some(0.0),
            halation: Some(1.5),
        }
    }

    fn session_on(paper: Option<&str>) -> PrintSession {
        let mut session = PrintSession::new("engine 1", Vec::new());
        session.settings.print.paper = paper.map(Into::into);
        session
    }

    #[test]
    fn photo_without_changes_uses_the_session_settings() {
        let mut session = session_on(Some("kodak_2383"));
        session.settings.print.exposure = 1.0;
        session.settings.film_format = FilmFormat::Mm66;

        let settings = session.effective_settings(&SessionPhoto::new("a.raf"));

        assert_eq!(settings, session.settings);
    }

    #[test]
    fn each_change_replaces_the_session_value() {
        let mut session = session_on(Some("kodak_2383"));
        session.settings.print.exposure = 1.0;
        let photo = SessionPhoto {
            overrides: all_overrides(),
            ..SessionPhoto::new("a.raf")
        };

        let settings = session.effective_settings(&photo);

        let expected = SessionSettings {
            print: PrintSettings {
                film: "kodak_ektar_100".into(),
                paper: Some("kodak_2393".into()),
                // Not 1.5: the change is not added to the session value.
                exposure: 0.5,
                temperature: 0.1,
                tint: -0.1,
                print_exposure: -0.25,
                filter_magenta: 5.0,
                filter_yellow: -7.0,
                effects: false,
                grain: 0.0,
                halation: 1.5,
            },
            film_format: FilmFormat::Mm67,
        };
        assert_eq!(settings, expected);
    }

    #[test]
    fn photo_with_its_own_film_keeps_the_session_paper() {
        let mut photo = SessionPhoto::new("a.raf");
        photo.overrides.film = Some("kodak_ektar_100".into());

        for paper in [Some("kodak_2383"), None] {
            let settings = session_on(paper).effective_settings(&photo);
            assert_eq!(settings.print.film, "kodak_ektar_100");
            assert_eq!(settings.print.paper.as_deref(), paper);
        }
    }

    #[test]
    fn long_turned_crop_can_pass_the_edge_a_little() {
        let crop = NormRect {
            x: -0.007,
            y: 0.45,
            width: 1.014,
            height: 0.1,
        };

        assert_eq!(limited_crop(crop), Some(crop));
    }
}
