//! The roll: its frames, settings, and the parameters of the analysis.

use std::path::PathBuf;

use inverso_core::{C41Params, EndPointPercentiles, NormRect, ToneCurve};
use serde::{Deserialize, Serialize};

/// Film process of a roll.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FilmType {
    /// Color negative film.
    #[default]
    C41,
}

/// Film format of a roll.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum FilmFormat {
    /// 35 mm film, 36 × 24 mm frames.
    #[default]
    #[serde(rename = "35mm")]
    Mm35,
}

/// Changes of one frame relative to the roll parameters.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FrameOverrides {}

impl FrameOverrides {
    /// Returns `true` if the frame uses only the roll parameters.
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// One scan file of the roll.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Frame {
    /// Frame number on the film.
    pub number: u32,
    /// Path of the scan file. The project file stores it relative to itself.
    pub source: PathBuf,
    #[serde(default, skip_serializing_if = "FrameOverrides::is_empty")]
    pub overrides: FrameOverrides,
}

impl Frame {
    /// Makes a frame without overrides.
    pub fn new(number: u32, source: impl Into<PathBuf>) -> Self {
        Self {
            number,
            source: source.into(),
            overrides: FrameOverrides::default(),
        }
    }
}

/// A roll of film: the frames and the parameters that all frames share.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Roll {
    pub film: FilmType,
    pub format: FilmFormat,
    /// Photo of the light source without film, for the flat-field correction.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flat_field: Option<PathBuf>,
    /// Manual crop of all frames, in normalized source coordinates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crop: Option<NormRect>,
    /// Fine rotation of the crop in degrees, positive = clockwise. It has
    /// an effect only together with `crop`.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub rotation: f32,
    /// Area with only film base. Without it, the analysis uses a high
    /// percentile of each frame.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub film_base_rect: Option<NormRect>,
    #[serde(default)]
    pub end_point_percentiles: EndPointPercentiles,
    #[serde(default)]
    pub curve: ToneCurve,
    /// Result of the analysis; `None` until the roll is analyzed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub c41: Option<C41Params>,
    #[serde(default)]
    pub frames: Vec<Frame>,
}

impl Roll {
    /// Makes a roll with default settings that is not analyzed yet.
    pub fn new(film: FilmType, format: FilmFormat, frames: Vec<Frame>) -> Self {
        Self {
            film,
            format,
            flat_field: None,
            crop: None,
            rotation: 0.0,
            film_base_rect: None,
            end_point_percentiles: EndPointPercentiles::default(),
            curve: ToneCurve::default(),
            c41: None,
            frames,
        }
    }
}

/// Lets the project file omit a rotation of zero.
fn is_zero(value: &f32) -> bool {
    *value == 0.0
}
