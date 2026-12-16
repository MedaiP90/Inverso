//! The parameters of one frame: roll parameters, detection results, and
//! frame overrides merged into one value.

use inverso_core::{
    Corrections, DustStrength, EndPoints, FilmBase, NegativeParams, NormRect, ToneCurve,
    rebase_slide_points,
};
use inverso_project::{CropOffset, Frame, Orientation, Roll};

/// The whole scan as a crop.
const FULL_SCAN: NormRect = NormRect {
    x: 0.0,
    y: 0.0,
    width: 1.0,
    height: 1.0,
};

/// The values that the conversion of one frame uses.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FrameParams {
    /// Crop in normalized source coordinates and its rotation in degrees;
    /// `None` means the full scan.
    pub crop: Option<(NormRect, f32)>,
    /// Horizontal mirror of the converted frame, before the orientation.
    pub mirror: bool,
    pub orientation: Orientation,
    /// Fine exposure and white balance; the default changes nothing.
    pub corrections: Corrections,
    /// Manual film base; `None` means the automatic film base of the roll
    /// analysis.
    pub film_base: Option<FilmBase>,
    /// Manual density end points; `None` means the automatic end points of
    /// the roll analysis.
    pub end_points: Option<EndPoints>,
    /// Gray-world white balance of a slide frame.
    pub gray_world: bool,
}

/// Merges the parameters of `frame` in this order, the first that is set
/// wins: the frame overrides, then the roll values, then the detection.
///
/// The crop comes from the override, else from the detected crop with the
/// roll crop offset, else from the manual roll crop, else from the
/// detected crop. An override of only the crop or only the rotation keeps
/// the other value.
pub fn effective_params(roll: &Roll, frame: &Frame) -> FrameParams {
    let overrides = &frame.overrides;
    let roll_crop = roll_crop(roll, frame);
    let crop = if overrides.crop.is_none() && overrides.rotation.is_none() {
        roll_crop
    } else {
        let (rect, angle) = roll_crop.unwrap_or((FULL_SCAN, 0.0));
        Some((
            overrides.crop.unwrap_or(rect),
            overrides.rotation.unwrap_or(angle),
        ))
    };
    FrameParams {
        crop,
        mirror: overrides.mirror,
        orientation: overrides.orientation.unwrap_or_default(),
        corrections: Corrections {
            exposure: overrides.exposure.unwrap_or_default(),
            temperature: overrides.temperature.unwrap_or_default(),
            tint: overrides.tint.unwrap_or_default(),
        },
        film_base: overrides.film_base,
        end_points: overrides.end_points.or(roll.end_points),
        gray_world: overrides.gray_world.unwrap_or_default(),
    }
}

/// Density end points of the conversion of `frame`: the manual ones of the
/// frame, else the manual ones of the roll, else the automatic ones of the
/// frame. With a manual film base, the automatic end points found with that
/// base win over the manual roll end points; see
/// [`NegativeParams::rebase_end_points`] (for a slide, the black point of the
/// manual base: [`rebase_slide_points`]). A frame from a project analyzed before
/// per-frame end points uses the automatic roll end points of `params`.
pub fn frame_end_points(roll: &Roll, frame: &Frame, params: &NegativeParams) -> EndPoints {
    let overrides = &frame.overrides;
    let roll_points = roll.end_points.filter(|_| overrides.film_base.is_none());
    overrides.end_points.or(roll_points).unwrap_or_else(|| {
        let automatic = frame.auto_end_points.unwrap_or(params.end_points);
        if roll.film.is_slide() {
            rebase_slide_points(automatic, overrides.film_base)
        } else {
            params.rebase_end_points(automatic, overrides.film_base)
        }
    })
}

/// Tone curve of `frame`: its own curve, else the roll curve.
pub fn frame_curve<'a>(roll: &'a Roll, frame: &'a Frame) -> &'a ToneCurve {
    frame.overrides.curve.as_ref().unwrap_or(&roll.curve)
}

/// Dust removal strength of `frame`: its own strength, else the roll
/// strength.
pub fn frame_dust_strength(roll: &Roll, frame: &Frame) -> DustStrength {
    frame.overrides.dust_removal.unwrap_or(roll.dust_strength)
}

/// The difference from the `detected` crop to the `edited` crop, both with
/// their rotation in degrees.
pub fn crop_offset(detected: (NormRect, f32), edited: (NormRect, f32)) -> CropOffset {
    let ((from, from_angle), (to, to_angle)) = (detected, edited);
    CropOffset {
        x: to.x - from.x,
        y: to.y - from.y,
        width: to.width - from.width,
        height: to.height - from.height,
        rotation: to_angle - from_angle,
    }
}

/// Crop of `frame` from the roll values and the detection, without the
/// frame overrides.
fn roll_crop(roll: &Roll, frame: &Frame) -> Option<(NormRect, f32)> {
    let detected = frame
        .geometry
        .as_ref()
        .map(|geometry| (geometry.crop, geometry.angle_deg));
    match (roll.crop_offset, detected) {
        (Some(offset), Some(detected)) => Some(offset_crop(detected, offset)),
        _ => roll.crop.map(|crop| (crop, roll.rotation)).or(detected),
    }
}

/// Moves the `detected` crop by `offset`. The result stays inside the scan.
fn offset_crop((rect, angle): (NormRect, f32), offset: CropOffset) -> (NormRect, f32) {
    let left = (rect.x + offset.x).clamp(0.0, 1.0);
    let top = (rect.y + offset.y).clamp(0.0, 1.0);
    let right = (rect.x + offset.x + rect.width + offset.width).clamp(left, 1.0);
    let bottom = (rect.y + offset.y + rect.height + offset.height).clamp(top, 1.0);
    let rect = NormRect {
        x: left,
        y: top,
        width: right - left,
        height: bottom - top,
    };
    (rect, angle + offset.rotation)
}

#[cfg(test)]
mod tests {
    use inverso_core::DensityRange;
    use inverso_detect::{ConfidenceFactors, FrameGeometry};
    use inverso_project::{FilmFormat, FilmType};

    use super::*;

    fn rect(x: f32, y: f32, width: f32, height: f32) -> NormRect {
        NormRect {
            x,
            y,
            width,
            height,
        }
    }

    fn detected(crop: NormRect, angle_deg: f32) -> FrameGeometry {
        FrameGeometry {
            angle_deg,
            quad: [[0.0; 2]; 4],
            crop,
            confidence: 1.0,
            confidence_factors: ConfidenceFactors {
                edge_strength: 1.0,
                edge_coverage: 1.0,
                aspect_ratio: 1.0,
                parallel_sides: 1.0,
                holder_limited: 1.0,
                weak_sides: 1.0,
            },
            flags: Vec::new(),
            fallback_sides: Vec::new(),
        }
    }

    /// Frame 0 is detected, frame 1 is not.
    fn roll() -> Roll {
        let mut roll = Roll::new(
            FilmType::C41,
            FilmFormat::Mm35,
            vec![Frame::new(1, "1.raf"), Frame::new(2, "2.raf")],
        );
        roll.frames[0].geometry = Some(detected(rect(0.1, 0.1, 0.8, 0.7), 0.2));
        roll
    }

    #[test]
    fn without_overrides_the_detection_and_the_roll_values_apply() {
        let roll = roll();

        let params = effective_params(&roll, &roll.frames[0]);

        assert_eq!(params.crop, Some((rect(0.1, 0.1, 0.8, 0.7), 0.2)));
        assert_eq!(params.corrections, Corrections::default());
        assert_eq!(params.orientation, Orientation::Upright);
        assert_eq!(effective_params(&roll, &roll.frames[1]).crop, None);
    }

    #[test]
    fn overrides_replace_the_roll_values() {
        let mut roll = roll();
        let overrides = &mut roll.frames[0].overrides;
        overrides.exposure = Some(-1.0);
        overrides.orientation = Some(Orientation::Cw90);

        let params = effective_params(&roll, &roll.frames[0]);

        assert_eq!(params.corrections.exposure, -1.0);
        assert_eq!(params.corrections.tint, 0.0);
        assert_eq!(params.orientation, Orientation::Cw90);
    }

    #[test]
    fn the_frame_curve_wins_over_the_roll_curve() {
        let mut roll = roll();
        roll.curve.filmic.contrast = 2.0;
        let mut frame_curve_value = ToneCurve::default();
        frame_curve_value.filmic.contrast = 3.0;
        roll.frames[1].overrides.curve = Some(frame_curve_value.clone());

        assert_eq!(frame_curve(&roll, &roll.frames[0]), &roll.curve);
        assert_eq!(frame_curve(&roll, &roll.frames[1]), &frame_curve_value);
    }

    #[test]
    fn the_frame_dust_strength_wins_over_the_roll_strength() {
        let mut roll = roll();
        assert_eq!(
            frame_dust_strength(&roll, &roll.frames[0]),
            DustStrength::Off
        );

        roll.frames[0].overrides.dust_removal = Some(DustStrength::Medium);
        assert_eq!(
            frame_dust_strength(&roll, &roll.frames[0]),
            DustStrength::Medium
        );
        assert_eq!(
            frame_dust_strength(&roll, &roll.frames[1]),
            DustStrength::Off
        );

        roll.dust_strength = DustStrength::High;
        roll.frames[0].overrides.dust_removal = Some(DustStrength::Off);
        assert_eq!(
            frame_dust_strength(&roll, &roll.frames[0]),
            DustStrength::Off
        );
        assert_eq!(
            frame_dust_strength(&roll, &roll.frames[1]),
            DustStrength::High
        );
    }

    #[test]
    fn the_frame_end_points_win_over_the_roll_end_points() {
        let mut roll = roll();
        let roll_points = EndPoints::Rgb([DensityRange::new(0.1, 2.0); 3]);
        let frame_points = EndPoints::Gray(DensityRange::new(0.2, 1.5));
        assert_eq!(effective_params(&roll, &roll.frames[0]).end_points, None);

        roll.end_points = Some(roll_points);
        roll.frames[0].overrides.end_points = Some(frame_points);

        assert_eq!(
            effective_params(&roll, &roll.frames[0]).end_points,
            Some(frame_points)
        );
        assert_eq!(
            effective_params(&roll, &roll.frames[1]).end_points,
            Some(roll_points)
        );
    }

    #[test]
    fn a_rotation_override_keeps_the_detected_crop() {
        let mut roll = roll();
        roll.frames[0].overrides.rotation = Some(1.0);
        roll.frames[1].overrides.rotation = Some(1.0);

        assert_eq!(
            effective_params(&roll, &roll.frames[0]).crop,
            Some((rect(0.1, 0.1, 0.8, 0.7), 1.0))
        );
        assert_eq!(
            effective_params(&roll, &roll.frames[1]).crop,
            Some((FULL_SCAN, 1.0))
        );
    }

    #[test]
    fn the_crop_offset_moves_each_detected_crop() {
        let mut roll = roll();
        roll.crop = Some(rect(0.2, 0.2, 0.6, 0.6));
        roll.crop_offset = Some(CropOffset {
            x: -0.05,
            y: -0.2,
            width: 0.1,
            height: 0.1,
            rotation: 0.3,
        });

        let (crop, angle) = effective_params(&roll, &roll.frames[0]).crop.unwrap();

        // The top edge stops at the scan border.
        let expected = rect(0.05, 0.0, 0.9, 0.7);
        for (got, want) in [
            (crop.x, expected.x),
            (crop.y, expected.y),
            (crop.width, expected.width),
            (crop.height, expected.height),
            (angle, 0.5),
        ] {
            assert!((got - want).abs() < 1e-6, "{crop:?} {angle}");
        }
        // A frame without detection uses the manual roll crop.
        assert_eq!(
            effective_params(&roll, &roll.frames[1]).crop,
            Some((rect(0.2, 0.2, 0.6, 0.6), 0.0))
        );
    }

    #[test]
    fn the_offset_between_two_crops_gives_the_second_crop_back() {
        let from = (rect(0.11, 0.13, 0.78, 0.74), 0.2);
        let to = (rect(0.1, 0.12, 0.8, 0.76), 0.4);

        let (rect, angle) = offset_crop(from, crop_offset(from, to));

        assert!((rect.x - 0.1).abs() < 1e-6 && (rect.width - 0.8).abs() < 1e-6);
        assert!((rect.y - 0.12).abs() < 1e-6 && (rect.height - 0.76).abs() < 1e-6);
        assert!((angle - 0.4).abs() < 1e-6);
    }
}
