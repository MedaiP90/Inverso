//! The roll: its frames, settings, and the parameters of the analysis.

use std::fmt;
use std::path::PathBuf;

use inverso_core::{
    C41Params, CHANNELS, DensityRange, EndPointPercentiles, FilmBase, NormRect, ToneCurve,
};
use inverso_detect::{DetectParams, FrameGeometry, RollMedians};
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

impl fmt::Display for FilmType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::C41 => "C-41",
        })
    }
}

impl fmt::Display for FilmFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Mm35 => "35mm",
        })
    }
}

/// Turn of a frame by the user, in quarter turns clockwise. It comes after
/// the automatic turn that makes the long side of the crop horizontal.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Orientation {
    #[default]
    Upright,
    Cw90,
    Cw180,
    Cw270,
}

/// Manual dust corrections of one frame.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DustCorrections {}

/// Changes of one frame relative to the roll parameters. Each field stores
/// only a difference: `None` means the roll value or the automatic value.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FrameOverrides {
    /// Fine rotation of the crop in degrees, positive = clockwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotation: Option<f32>,
    /// Crop in normalized source coordinates, before the rotation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crop: Option<NormRect>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orientation: Option<Orientation>,
    /// Exposure correction in EV.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exposure: Option<f32>,
    /// Fine white balance on the blue-yellow axis; 0 = no change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f32>,
    /// Fine white balance on the green-magenta axis; 0 = no change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tint: Option<f32>,
    /// Manual film base of this frame (linear camera RGB at the reference
    /// exposure of the roll). It replaces the automatic film base of the
    /// roll analysis. The film base has no roll value: "Apply to roll" gives
    /// all frames the same override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub film_base: Option<FilmBase>,
    /// Manual density start and end point of each channel of this frame.
    /// It replaces the roll end points.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_points: Option<[DensityRange; CHANNELS]>,
    /// Tone curve of this frame. It replaces the roll curve.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub curve: Option<ToneCurve>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dust_removal: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dust_corrections: Option<DustCorrections>,
}

impl FrameOverrides {
    /// Returns `true` if the frame uses only the roll parameters.
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// Change of the detected crop and rotation that applies to all detected
/// frames of the roll. Each frame keeps its own position on the scan.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CropOffset {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    /// Rotation in degrees, positive = clockwise.
    pub rotation: f32,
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
    /// Detected rotation and crop; `None` if the detection did not run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub geometry: Option<FrameGeometry>,
    /// The user accepted the detected crop of a frame with a "Check" badge.
    /// A new detection clears it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub reviewed: bool,
    /// Automatic density end points of this frame: percentiles of its own
    /// densities inside its crop, with the automatic film base. `None` until
    /// the analysis finds them (projects analyzed before use the roll end
    /// points of `c41`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_end_points: Option<[DensityRange; CHANNELS]>,
}

impl Frame {
    /// Makes a frame without overrides.
    pub fn new(number: u32, source: impl Into<PathBuf>) -> Self {
        Self {
            number,
            source: source.into(),
            overrides: FrameOverrides::default(),
            geometry: None,
            reviewed: false,
            auto_end_points: None,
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
    /// Manual crop of all frames, in normalized source coordinates. It
    /// replaces the detected crop of each frame. With `crop_offset`, it is
    /// used only for the frames without a detected crop.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crop: Option<NormRect>,
    /// Fine rotation of the crop in degrees, positive = clockwise. It has
    /// an effect only together with `crop`.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub rotation: f32,
    /// Change of the detected crop of each frame; see [`CropOffset`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crop_offset: Option<CropOffset>,
    /// Exposure correction of all frames in EV.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub exposure: f32,
    /// Fine white balance of all frames; see [`FrameOverrides::temperature`].
    #[serde(default, skip_serializing_if = "is_zero")]
    pub temperature: f32,
    /// Fine white balance of all frames; see [`FrameOverrides::tint`].
    #[serde(default, skip_serializing_if = "is_zero")]
    pub tint: f32,
    /// Area with only film base. Without it, the analysis uses a high
    /// percentile of each frame.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub film_base_rect: Option<NormRect>,
    /// Manual density start and end point of each channel of all frames.
    /// It replaces the automatic end points of `c41`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_points: Option<[DensityRange; CHANNELS]>,
    #[serde(default)]
    pub end_point_percentiles: EndPointPercentiles,
    #[serde(default)]
    pub curve: ToneCurve,
    /// Parameters of the frame detection.
    #[serde(default)]
    pub detect_params: DetectParams,
    /// Median detected geometry of the roll; `None` without the detection
    /// or with fewer than 4 detected frames.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detect_medians: Option<RollMedians>,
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
            crop_offset: None,
            exposure: 0.0,
            temperature: 0.0,
            tint: 0.0,
            film_base_rect: None,
            end_points: None,
            end_point_percentiles: EndPointPercentiles::default(),
            curve: ToneCurve::default(),
            detect_params: DetectParams::default(),
            detect_medians: None,
            c41: None,
            frames,
        }
    }
}

/// Lets the project file omit a value of zero.
fn is_false(value: &bool) -> bool {
    !value
}

fn is_zero(value: &f32) -> bool {
    *value == 0.0
}
