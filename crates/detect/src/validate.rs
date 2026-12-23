//! Aspect ratio check and confidence score of one frame.

use serde::{Deserialize, Serialize};

use crate::fit::FrameFit;
use crate::params::DetectParams;
use crate::{FrameFormat, Side};

/// Aspect error at which the aspect factor reaches 0.
const ASPECT_ERROR_LIMIT: f32 = 0.10;
/// Angle difference of opposite sides at which the parallel factor reaches 0, in degrees.
const ANGLE_DIFFERENCE_LIMIT_DEG: f32 = 2.0;
/// Factor for each side that the holder limits.
const HOLDER_FACTOR: f32 = 0.9;
/// Factor for each weak side. One weak side puts a clean frame below the
/// default "Check" limit, because its position is only a guess.
const WEAK_SIDE_FACTOR: f32 = 0.75;

/// The factors of the confidence, each from 0.0 to 1.0. The debug output
/// and the UI show them as the reason for a low confidence.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ConfidenceFactors {
    /// Mean edge strength of the four sides, relative to a clear edge.
    pub edge_strength: f32,
    /// Mean inlier ratio of the four sides, counted only on the scan lines
    /// that cross the side.
    pub edge_coverage: f32,
    /// Agreement of the crop with the aspect ratio of the format.
    pub aspect_ratio: f32,
    /// Agreement of the angles of opposite sides.
    pub parallel_sides: f32,
    /// Penalty for the sides that the holder limits.
    pub holder_limited: f32,
    /// Penalty for the weak sides.
    pub weak_sides: f32,
}

impl ConfidenceFactors {
    /// Calculates the factors from the side fits. `spanned` is the share of
    /// the scan lines of each side (in [`Side::ALL`] order) that cross the
    /// side between its corners. `aspect_error` is `None` when the aspect
    /// check does not apply.
    pub(crate) fn new(
        fit: &FrameFit,
        spanned: [f32; 4],
        aspect_error: Option<f32>,
        params: &DetectParams,
    ) -> Self {
        Self {
            edge_strength: edge_strength_factor(fit, params),
            edge_coverage: edge_coverage_factor(fit, spanned),
            aspect_ratio: aspect_factor(aspect_error),
            parallel_sides: parallel_factor(opposite_angle_difference_deg(fit)),
            holder_limited: holder_factor(fit),
            weak_sides: weak_factor(fit),
        }
    }

    /// The confidence: the product of all factors.
    pub fn confidence(&self) -> f32 {
        self.edge_strength
            * self.edge_coverage
            * self.aspect_ratio
            * self.parallel_sides
            * self.holder_limited
            * self.weak_sides
    }
}

/// Relative difference of the crop ratio (long side / short side) to the
/// ratio of the format, so portrait and landscape crops are equal.
pub(crate) fn aspect_error(width: f32, height: f32, format: FrameFormat) -> f32 {
    let ratio = width.max(height) / width.min(height);
    (ratio / format.aspect_ratio() - 1.0).abs()
}

/// Largest angle difference of two opposite good sides, in degrees. 0.0 if
/// no pair of opposite sides is good.
pub(crate) fn opposite_angle_difference_deg(fit: &FrameFit) -> f32 {
    let good_angle = |side: Side| {
        fit.sides
            .iter()
            .find(|side_fit| side_fit.side == side && !side_fit.weak)
            .and_then(|side_fit| side_fit.line)
            .map(|line| line.axis_angle(side))
    };
    [Side::Top, Side::Left]
        .into_iter()
        .filter_map(|side| Some((good_angle(side)? - good_angle(side.opposite())?).abs()))
        .fold(0.0, f32::max)
        .to_degrees()
}

/// Mean over the sides of the edge strength relative to three times the
/// minimum gradient. A side without image-edge inliers (holder edges only,
/// or no inliers) counts as 1.0: the other factors carry its penalty.
fn edge_strength_factor(fit: &FrameFit, params: &DetectParams) -> f32 {
    let reference = 3.0 * params.min_gradient;
    mean(fit.sides.iter().map(|side_fit| {
        side_fit
            .mean_strength
            .map_or(1.0, |strength| (strength / reference).min(1.0))
    }))
}

/// Mean over the sides of the inlier ratio relative to the scan lines that
/// cross the side: scan lines near the corners can pass outside the image
/// area, so they cannot find its edge.
fn edge_coverage_factor(fit: &FrameFit, spanned: [f32; 4]) -> f32 {
    mean(fit.sides.iter().map(|side_fit| {
        let share = spanned[side_fit.side.index()].max(f32::EPSILON);
        (side_fit.inlier_ratio / share).min(1.0)
    }))
}

fn aspect_factor(aspect_error: Option<f32>) -> f32 {
    aspect_error.map_or(1.0, |error| 1.0 - (error / ASPECT_ERROR_LIMIT).min(1.0))
}

fn parallel_factor(angle_difference_deg: f32) -> f32 {
    1.0 - (angle_difference_deg / ANGLE_DIFFERENCE_LIMIT_DEG).min(1.0)
}

fn holder_factor(fit: &FrameFit) -> f32 {
    let holder_sides = fit
        .sides
        .iter()
        .filter(|side_fit| side_fit.holder_limited && !side_fit.weak)
        .count();
    HOLDER_FACTOR.powi(holder_sides as i32)
}

fn weak_factor(fit: &FrameFit) -> f32 {
    let weak_sides = fit.sides.iter().filter(|side_fit| side_fit.weak).count();
    WEAK_SIDE_FACTOR.powi(weak_sides as i32)
}

/// Mean of the values, 0.0 for no values.
fn mean(values: impl ExactSizeIterator<Item = f32>) -> f32 {
    let count = values.len().max(1) as f32;
    values.sum::<f32>() / count
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aspect_error_is_the_same_for_portrait_and_landscape() {
        let landscape = aspect_error(360.0, 240.0, FrameFormat::Mm35);
        let portrait = aspect_error(240.0, 360.0, FrameFormat::Mm35);
        assert!(landscape < 1e-6);
        assert_eq!(landscape, portrait);
        assert!((aspect_error(330.0, 240.0, FrameFormat::Mm35) - 1.0 / 12.0).abs() < 1e-6);
    }

    #[test]
    fn the_nominal_sizes_have_the_expected_aspect_ratios() {
        for format in [
            FrameFormat::Mm35,
            FrameFormat::Mm645,
            FrameFormat::Mm66,
            FrameFormat::Mm67,
            FrameFormat::Mm69,
        ] {
            let (long, short) = format.size_mm();
            assert!(aspect_error(long, short, format) < 0.002, "{format:?}");
        }
    }

    #[test]
    fn factors_follow_the_design_table() {
        assert_eq!(aspect_factor(None), 1.0);
        assert!((aspect_factor(Some(0.05)) - 0.5).abs() < 1e-6);
        assert_eq!(aspect_factor(Some(0.2)), 0.0);
        assert!((parallel_factor(0.5) - 0.75).abs() < 1e-6);
        assert_eq!(parallel_factor(3.0), 0.0);
    }
}
