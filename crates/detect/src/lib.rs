//! Frame detection: rotation, crop, roll consensus, and orientation.

pub mod consensus;
#[cfg(feature = "debug-images")]
mod debug;
pub mod fit;
mod geometry;
pub mod gradient;
pub mod mask;
pub mod masks;
pub mod params;
pub mod proxy;
pub mod scanlines;
mod validate;

#[cfg(test)]
mod test_scene;

pub use consensus::{RollDetection, RollMedians, detect_roll, detect_roll_with_masks};
pub use fit::{FrameFit, Line, SideFit, fit_frame, fit_side};
pub use gradient::Gradients;
pub use mask::Mask;
pub use masks::{FrameMasks, RollEstimates, frame_masks};
pub use params::DetectParams;
pub use proxy::Proxy;
pub use scanlines::{EdgeCandidate, SideEdges, scan_side};
pub use validate::ConfidenceFactors;

use std::path::Path;

use inverso_core::{LinearImage, NormRect};
use serde::{Deserialize, Serialize};

/// Polarity of the film for the detection. It sets the direction of the
/// rebate → image area transition and the rules of the masks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Polarity {
    /// C-41 and B&W negatives: bright rebate, darker image area.
    Negative,
    /// E-6 slides: dark rebate, brighter image area.
    Slide,
}

/// Film format for the detection. It sets the expected aspect ratio.
///
/// The 120 ratios come from the real image areas of the cameras, not from
/// the nominal names: for example a 6x7 frame is about 56 × 70 mm (1.24),
/// not 6:7 (1.17).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FrameFormat {
    /// 35mm film, 36 × 24 mm frames.
    #[default]
    Mm35,
    /// 120 film, 6x4.5 (about 56 × 41.5 mm).
    Mm645,
    /// 120 film, 6x6 (about 56 × 56 mm).
    Mm66,
    /// 120 film, 6x7 (about 56 × 69.5 mm).
    Mm67,
    /// 120 film, 6x9 (about 56 × 84 mm).
    Mm69,
    /// 120 film of an unknown format: the detection selects the 120 format
    /// with the nearest aspect ratio.
    Auto120,
}

impl FrameFormat {
    /// The 120 formats that [`FrameFormat::Auto120`] selects from.
    pub const MEDIUM: [Self; 4] = [Self::Mm645, Self::Mm66, Self::Mm67, Self::Mm69];

    /// Expected ratio of the long side to the short side of the image area.
    /// `None` for [`FrameFormat::Auto120`]: use [`FrameFormat::resolve`].
    pub fn aspect_ratio(self) -> Option<f32> {
        match self {
            Self::Mm35 | Self::Mm69 => Some(1.5),
            Self::Mm645 => Some(1.35),
            Self::Mm66 => Some(1.0),
            Self::Mm67 => Some(1.24),
            Self::Auto120 => None,
        }
    }

    /// The format that a crop with `ratio` (long side / short side) has:
    /// the 120 format with the nearest aspect ratio for
    /// [`FrameFormat::Auto120`], else `self`.
    pub fn resolve(self, ratio: f32) -> Self {
        if self != Self::Auto120 {
            return self;
        }
        let error = |format: &Self| format.ratio_error(ratio);
        Self::MEDIUM
            .into_iter()
            .min_by(|a, b| error(a).total_cmp(&error(b)))
            .unwrap_or(self)
    }

    /// Relative difference of `ratio` to the ratio of the resolved format.
    pub(crate) fn ratio_error(self, ratio: f32) -> f32 {
        let expected = self.resolve(ratio).aspect_ratio().unwrap_or(ratio);
        (ratio / expected - 1.0).abs()
    }
}

/// One side of the image area.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Side {
    Top,
    Bottom,
    Left,
    Right,
}

impl Side {
    /// All four sides.
    pub const ALL: [Side; 4] = [Side::Top, Side::Bottom, Side::Left, Side::Right];

    /// Position of the side in [`Side::ALL`].
    pub(crate) fn index(self) -> usize {
        self as usize
    }

    /// The side across the image area.
    pub fn opposite(self) -> Side {
        match self {
            Side::Top => Side::Bottom,
            Side::Bottom => Side::Top,
            Side::Left => Side::Right,
            Side::Right => Side::Left,
        }
    }

    /// `true` for the left and right sides, which give the width.
    pub(crate) fn is_vertical(self) -> bool {
        matches!(self, Side::Left | Side::Right)
    }
}

/// Reason for a low confidence of a detection. The UI uses it for the
/// "Check" badge.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DetectionFlag {
    /// The side has too few inliers. A fallback sets its position.
    WeakEdge(Side),
    /// The holder, not the image edge, limits the side.
    HolderLimitsSide(Side),
    /// The crop does not have the aspect ratio of the format.
    AspectRatioMismatch,
    /// The roll median replaced values of the frame.
    FarFromRollMedian,
    /// Two opposite sides differ by more than the rectangle tolerance.
    SidesNotParallel,
}

/// Detected geometry of one frame. All positions are normalized (0.0–1.0)
/// coordinates of the scan before rotation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FrameGeometry {
    /// Rotation of the image area in degrees, positive = clockwise in image
    /// coordinates (y points down). The crop turns by this angle.
    pub angle_deg: f32,
    /// Corners of the image area: top-left, top-right, bottom-right, bottom-left.
    pub quad: [[f32; 2]; 4],
    /// Final crop after the inner margin. Its center and size are in the
    /// rotated frame, as `inverso_core::crop_rotate` expects.
    pub crop: NormRect,
    /// 0.0 = no confidence, 1.0 = full confidence.
    pub confidence: f32,
    /// The factors of `confidence`: the reason for a low value.
    pub confidence_factors: ConfidenceFactors,
    pub flags: Vec<DetectionFlag>,
    /// Sides that the weak-side fallback set. Their position comes from the
    /// opposite side and the expected size, so the aspect check skips them.
    pub fallback_sides: Vec<Side>,
}

impl FrameGeometry {
    /// `true` if the user must check the crop ("Check" badge): the roll
    /// consensus replaced values of the frame, the crop has the wrong aspect
    /// ratio, or no side was found. The confidence score is not used: on the
    /// test rolls it does not separate good and bad frames.
    pub fn needs_check(&self) -> bool {
        self.flags.iter().any(|flag| {
            matches!(
                flag,
                DetectionFlag::FarFromRollMedian | DetectionFlag::AspectRatioMismatch
            )
        }) || !self.angle_is_measured()
    }

    /// `false` if all four sides are weak: then no side gave the angle, and
    /// the detection keeps the scan axes (0°) only as a guess.
    pub fn angle_is_measured(&self) -> bool {
        !Side::ALL
            .iter()
            .all(|&side| self.flags.contains(&DetectionFlag::WeakEdge(side)))
    }
}

/// Detects the rotation and the crop of one scan.
///
/// `image` is the linear RGB scan after the flat-field correction. `roll`
/// holds the roll estimates of the second pass (empty in the first pass).
pub fn detect_frame(
    image: &LinearImage,
    polarity: Polarity,
    format: FrameFormat,
    params: &DetectParams,
    roll: RollEstimates<'_>,
) -> FrameGeometry {
    let proxy = Proxy::new(image, params.proxy_long_side, params.blur_sigma);
    detect_proxy(&proxy, polarity, format, params, roll, None).0
}

/// Where one detection run writes its debug images: the folder, the
/// 0-based frame index, and the pass (1 or 2). Without the `debug-images`
/// feature nothing is written.
#[derive(Clone, Copy, Debug)]
#[cfg_attr(not(feature = "debug-images"), allow(dead_code))]
pub(crate) struct DebugRun<'a> {
    pub dir: &'a Path,
    pub index: usize,
    pub pass: u8,
}

/// Detects the geometry of one proxy. It also returns the masks, which give
/// the roll estimates. With `debug`, it writes the debug images of the run.
pub(crate) fn detect_proxy(
    proxy: &Proxy,
    polarity: Polarity,
    format: FrameFormat,
    params: &DetectParams,
    roll: RollEstimates<'_>,
    debug: Option<DebugRun<'_>>,
) -> (FrameGeometry, FrameMasks) {
    let masks = frame_masks(proxy, polarity, params, roll);
    let gradients = Gradients::new(proxy.blurred_density(), proxy.width());
    let edges = Side::ALL.map(|side| {
        let across = if side.is_vertical() {
            proxy.width()
        } else {
            proxy.height()
        };
        let expected_depth = roll
            .edges
            .map(|depths| depths[side.index()] * across as f32);
        scan_side(
            proxy,
            &gradients,
            &masks,
            polarity,
            side,
            params,
            expected_depth,
        )
    });
    let fit = fit_frame(&edges, params);
    let geometry = geometry::frame_geometry(&fit, &edges, &masks.holder, format, params, roll.crop);
    #[cfg(feature = "debug-images")]
    if let Some(run) = debug {
        let data = debug::DebugData {
            proxy,
            masks: &masks,
            edges: &edges,
            fit: &fit,
            geometry: &geometry,
            params,
        };
        debug::write(run, &data);
    }
    #[cfg(not(feature = "debug-images"))]
    let _ = debug;
    (geometry, masks)
}

#[cfg(test)]
mod format_tests {
    use super::*;

    #[test]
    fn auto_120_resolves_to_the_nearest_ratio() {
        let auto = FrameFormat::Auto120;
        assert_eq!(auto.resolve(1.02), FrameFormat::Mm66);
        assert_eq!(auto.resolve(1.25), FrameFormat::Mm67);
        assert_eq!(auto.resolve(1.33), FrameFormat::Mm645);
        assert_eq!(auto.resolve(1.48), FrameFormat::Mm69);
        assert_eq!(FrameFormat::Mm35.resolve(1.0), FrameFormat::Mm35);
        assert!(auto.ratio_error(1.25) < 0.01);
    }
}
