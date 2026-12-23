//! The roll: its frames, settings, and the parameters of the analysis.

use std::fmt;
use std::path::PathBuf;

use inverso_core::{
    BwSource, DefectSettings, EndPointPercentiles, EndPoints, FilmBase, FilmType, NegativeParams,
    NormRect, ToneCurve,
};
use inverso_detect::{DetectParams, FrameGeometry, RollMedians};
use serde::{Deserialize, Serialize};

use crate::fringe_removal::FringeRemoval;
use crate::metadata::RollMetadata;

/// Largest rotation of the crop in degrees, both ways. The detection finds
/// at most ±7°, so the user can go a little past it.
pub const MAX_ROTATION_DEGREES: f32 = 10.0;

/// Channels of the exported TIFF of a B&W roll.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BwOutput {
    /// One gray channel with a gray ICC profile.
    #[default]
    Gray,
    /// The gray value in all three channels with the RGB profile.
    Rgb,
}

/// Film format of a roll.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum FilmFormat {
    /// 35 mm film, 36 × 24 mm frames.
    #[default]
    #[serde(rename = "35mm")]
    Mm35,
    /// 120 film, 6x4.5.
    #[serde(rename = "6x4.5")]
    Mm645,
    /// 120 film, 6x6.
    #[serde(rename = "6x6")]
    Mm66,
    /// 120 film, 6x7.
    #[serde(rename = "6x7")]
    Mm67,
    /// 120 film, 6x9.
    #[serde(rename = "6x9")]
    Mm69,
}

impl FilmFormat {
    /// All formats, in the order of the roll settings.
    pub const ALL: [Self; 5] = [Self::Mm35, Self::Mm645, Self::Mm66, Self::Mm67, Self::Mm69];
}

impl fmt::Display for BwOutput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Gray => "Grayscale",
            Self::Rgb => "RGB",
        })
    }
}

impl fmt::Display for FilmFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Mm35 => "35mm",
            Self::Mm645 => "6x4.5",
            Self::Mm66 => "6x6",
            Self::Mm67 => "6x7",
            Self::Mm69 => "6x9",
        })
    }
}

/// Turn of the cropped frame by the user, in quarter turns clockwise. It
/// comes after the mirror of the frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Orientation {
    #[default]
    Upright,
    Cw90,
    Cw180,
    Cw270,
}

impl Orientation {
    /// Number of quarter turns clockwise, 0 to 3.
    pub fn quarter_turns(self) -> u8 {
        self as u8
    }

    /// The orientation after `quarter_turns` clockwise from upright. A
    /// negative value turns counterclockwise.
    pub fn from_quarter_turns(quarter_turns: i32) -> Self {
        match quarter_turns.rem_euclid(4) {
            0 => Self::Upright,
            1 => Self::Cw90,
            2 => Self::Cw180,
            _ => Self::Cw270,
        }
    }
}

/// A round spot that the user marked on the scan.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct DustSpot {
    /// Center in normalized source coordinates, before the rotation.
    pub x: f32,
    pub y: f32,
    /// Radius as a fraction of the long side of the scan.
    pub radius: f32,
}

/// What a detection area does with the detected defects.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AreaKind {
    /// Only defects in the include areas are repaired.
    Include,
    /// Defects in an exclude area stay as they are.
    Exclude,
}

/// A rectangle that the user drew on the frame to limit the automatic
/// defect detection. The corners are in normalized source coordinates,
/// before the rotation, in drawing order. With a rotated crop the rectangle
/// is not aligned with the scan, so all four corners are stored.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct DetectionArea {
    pub kind: AreaKind,
    pub corners: [[f32; 2]; 4],
}

/// Manual dust corrections of one frame. They stay stored when the defect
/// detection of the frame is off, so they act again when it is on.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ManualDust {
    /// Spots to repair that the automatic detection did not find.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub added: Vec<DustSpot>,
    /// Spots that the automatic detection found, but that are image
    /// detail. Each detected spot that one of them touches stays as it is.
    /// They have no effect while no detection runs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub removed: Vec<DustSpot>,
    /// Areas that limit the automatic detection. They have no effect on
    /// the added spots, and none while no detection runs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub areas: Vec<DetectionArea>,
}

impl ManualDust {
    /// Returns `true` if the user marked no spot and drew no area.
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty() && self.areas.is_empty()
    }
}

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
    /// Horizontal mirror of the cropped frame, before the orientation.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mirror: bool,
    /// Exposure correction in EV; see `inverso_core::Corrections`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exposure: Option<f32>,
    /// Fine white balance on the blue-yellow axis, -1.0 to 1.0; 0 = no
    /// change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f32>,
    /// Fine white balance on the green-magenta axis, -1.0 to 1.0; 0 = no
    /// change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tint: Option<f32>,
    /// Manual film base of this frame (linear camera RGB at the reference
    /// exposure of the roll). It replaces the automatic film base of the
    /// roll analysis. The film base has no roll value: "Apply to roll" gives
    /// all frames the same override. On a slide film it is the black point.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub film_base: Option<FilmBase>,
    /// Manual density start and end point of each channel of this frame.
    /// It replaces the roll end points. On a slide film they are the black
    /// and white point as `log10` of the linear values.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_points: Option<EndPoints>,
    /// Gray-world white balance of a slide frame: the midtones become
    /// neutral on average. `None` is off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gray_world: Option<bool>,
    /// Tone curve of this frame. It replaces the roll curve.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub curve: Option<ToneCurve>,
    #[serde(default, skip_serializing_if = "ManualDust::is_empty")]
    pub manual_dust: ManualDust,
    /// Automatic detection of dust, hairs and scratches on this frame;
    /// `None` is off. The detection has no roll value, because it is slow.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub defects: Option<DefectSettings>,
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
    /// points of `negative`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_end_points: Option<EndPoints>,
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
    /// Camera value of a B&W conversion; not used for color film.
    #[serde(default, skip_serializing_if = "is_default")]
    pub bw_source: BwSource,
    /// Channels of the exported files of a B&W roll; not used for color
    /// film.
    #[serde(default, skip_serializing_if = "is_default")]
    pub bw_output: BwOutput,
    /// Photo of the light source without film, for the flat-field correction.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flat_field: Option<PathBuf>,
    /// Removal of the color fringes of the scanning lens. `None` until the
    /// user turns it on for the first time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fringe_removal: Option<FringeRemoval>,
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
    /// Area with only film base. Without it, the analysis uses a high
    /// percentile of each frame.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub film_base_rect: Option<NormRect>,
    /// Manual density start and end point of each channel of all frames.
    /// It replaces the automatic end points of `negative`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_points: Option<EndPoints>,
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
    /// Result of the analysis; `None` until the roll is analyzed. Its film
    /// base and end points are gray for a B&W roll. On a slide film the film
    /// base is the black point and the end points are `log10` values. Format version 3 and
    /// earlier call it `c41`.
    #[serde(default, alias = "c41", skip_serializing_if = "Option::is_none")]
    pub negative: Option<NegativeParams>,
    /// Analog metadata that the user enters for all frames.
    #[serde(default, skip_serializing_if = "is_default")]
    pub metadata: RollMetadata,
    /// The last export settings and output folder of the roll. The project
    /// keeps them as a raw table, because their types belong to the export
    /// code; the app reads them and uses the defaults if they are not valid.
    #[serde(default, rename = "export", skip_serializing_if = "Option::is_none")]
    pub last_export: Option<toml::Table>,
    #[serde(default)]
    pub frames: Vec<Frame>,
}

impl Roll {
    /// Makes a roll with default settings that is not analyzed yet.
    pub fn new(film: FilmType, format: FilmFormat, frames: Vec<Frame>) -> Self {
        Self {
            film,
            format,
            bw_source: BwSource::default(),
            bw_output: BwOutput::default(),
            flat_field: None,
            fringe_removal: None,
            crop: None,
            rotation: 0.0,
            crop_offset: None,
            film_base_rect: None,
            end_points: None,
            end_point_percentiles: EndPointPercentiles::default(),
            curve: ToneCurve::default(),
            detect_params: DetectParams::default(),
            detect_medians: None,
            negative: None,
            metadata: RollMetadata::default(),
            last_export: None,
            frames,
        }
    }

    /// Changes the film type. A new type clears the analysis and the
    /// manual film base and end points, because each type has its own
    /// number of channels or its own value space.
    pub fn set_film(&mut self, film: FilmType) {
        if film == self.film {
            return;
        }
        self.film = film;
        self.negative = None;
        self.end_points = None;
        for frame in &mut self.frames {
            frame.auto_end_points = None;
            frame.overrides.film_base = None;
            frame.overrides.end_points = None;
        }
    }
}

pub(crate) fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

/// Lets the project file omit a value of zero.
pub(crate) fn is_false(value: &bool) -> bool {
    !value
}

pub(crate) fn is_zero(value: &f32) -> bool {
    *value == 0.0
}

#[cfg(test)]
mod tests {
    use inverso_core::{DensityRange, EndPoints, FilmBase, NegativeParams};

    use super::*;

    #[test]
    fn a_new_film_type_clears_the_channel_values() {
        let mut roll = Roll::new(
            FilmType::C41,
            FilmFormat::Mm35,
            vec![Frame::new(1, "1.raf")],
        );
        let points = EndPoints::Rgb([DensityRange::new(0.1, 1.5); 3]);
        let base = FilmBase::try_new([0.8, 0.5, 0.3]).unwrap();
        roll.negative = Some(NegativeParams {
            film_base: base,
            end_points: points,
            reference_exposure: None,
        });
        roll.end_points = Some(points);
        roll.frames[0].auto_end_points = Some(points);
        roll.frames[0].overrides.film_base = Some(base);
        roll.frames[0].overrides.exposure = Some(0.5);
        let analyzed = roll.clone();

        roll.set_film(FilmType::C41);
        assert_eq!(roll, analyzed);
        roll.set_film(FilmType::Bw);

        assert_eq!(roll.film, FilmType::Bw);
        assert!(roll.negative.is_none() && roll.end_points.is_none());
        assert!(roll.frames[0].auto_end_points.is_none());
        assert_eq!(roll.frames[0].overrides.film_base, None);
        assert_eq!(roll.frames[0].overrides.exposure, Some(0.5));
    }
}
