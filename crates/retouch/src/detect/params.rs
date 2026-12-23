//! Parameters of the defect detector.

use std::ops::RangeInclusive;

/// Pixel count of a 24 MP scan, which has the reference scale.
const REFERENCE_PIXELS: f64 = 24.0e6;

/// Limits of the scale factor. Outside them the scaled parameters are not
/// useful.
const MIN_FACTOR: f32 = 0.25;
const MAX_FACTOR: f32 = 4.0;

/// Smallest noise block: a robust spread needs enough pixels.
const MIN_NOISE_BLOCK_PX: usize = 16;
/// Smallest Hessian scale: a smaller one only measures pixel noise.
const MIN_LINE_SCALE_HALF_PX: f32 = 0.7;
/// Smallest region area: a region of 1 px is noise.
const MIN_REGION_AREA_PX: f32 = 2.0;

/// Pixel size of the frame on the film. The detector parameters are for
/// 166.7 px/mm (a 35mm frame on the 6000 px side of a 24 MP scan).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct PixelScale(f32);

impl PixelScale {
    /// Pixels per mm on the film at which the factor is 1.
    pub const REFERENCE_PX_PER_MM: f32 = 6000.0 / 36.0;

    /// Scale from the pixels per mm of the frame on the film.
    pub fn from_px_per_mm(px_per_mm: f32) -> Self {
        Self::from_factor(px_per_mm / Self::REFERENCE_PX_PER_MM)
    }

    /// Scale from the size of the full scan, for callers that do not know
    /// the film size: `sqrt(megapixels / 24)`.
    ///
    /// Give the size of the full scan, not of a crop or a test tile: these
    /// have the grain and dust size of their scan.
    pub fn from_scan_size(width: usize, height: usize) -> Self {
        Self::from_factor(((width as f64 * height as f64) / REFERENCE_PIXELS).sqrt() as f32)
    }

    fn from_factor(factor: f32) -> Self {
        Self(factor.clamp(MIN_FACTOR, MAX_FACTOR))
    }

    /// Factor for the pixel parameters (areas use its square).
    pub fn factor(self) -> f32 {
        self.0
    }
}

/// Parameters of the detector. All pixel values are for 166.7 px/mm (a
/// 35mm frame on the 6000 px side of a 24 MP scan); [`PixelScale`] adapts
/// them to other scans (areas with its square).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DetectParams {
    /// Side of the blocks that sample the grain noise.
    pub noise_block_px: usize,
    /// Number of density bins of the noise table.
    pub noise_bins: usize,
    /// Radius of the background estimators, at quarter resolution.
    pub background_radius_quarter_px: f32,
    /// Octagon radii of the spot top-hats.
    pub spot_radii_px: [f32; 4],
    pub spot_z_high: f32,
    pub spot_z_low: f32,
    /// Hessian scales of the line filter, at half resolution.
    pub line_scales_half_px: [f32; 4],
    pub line_z_high: f32,
    pub line_z_low: f32,
    /// Runs the line filter at full resolution, for 1 px scratches.
    pub line_full_res: bool,
    /// Largest angle of the oriented line filter from the film axis.
    pub oriented_max_angle_deg: f32,
    /// Segment length of the oriented line filter.
    pub oriented_length_px: f32,
    /// Smallest region area.
    pub min_area_px: f32,
    /// Largest area of a spot component (about 34 px diameter).
    pub max_spot_area_px: f32,
    /// Largest ratio of the main axes of a dust spot.
    pub max_dust_elongation: f32,
    pub hair_min_length_px: f32,
    pub scratch_min_length_px: f32,
    /// Largest RMS distance of a scratch skeleton from a straight line.
    pub scratch_max_fit_residual_px: f32,
    /// Smallest side of the feature box around a region.
    pub feature_box_min_px: f32,
    /// Radius of the box mean of the texture high-pass.
    pub texture_radius_px: f32,
    /// Line length above which the length feature starts.
    pub short_line_length_px: f32,
    /// Line length that gives the full length feature.
    pub full_line_length_px: f32,
    /// Distance from the region in which the context feature looks for
    /// background gradients.
    pub context_reach_px: f32,
    /// Neutrality spread `c` at which `f_n` falls to 0.
    pub neutrality_c_max: f32,
    /// Axis alignment is 1 up to this angle from the film axis.
    pub axis_full_deg: f32,
    /// Axis alignment falls to 0 at this angle from the film axis.
    pub axis_zero_deg: f32,
    /// Lowest accepted score.
    pub accept_threshold: f32,
    /// Spot candidates per megapixel of a low-density cell that mark it as
    /// a star field.
    pub star_field_density_per_mp: f32,
    /// Side of the cells of the star field rule.
    pub star_cell_px: f32,
    /// A cell has a low density if its background is in this lowest part
    /// of the frame density range.
    pub star_low_density_fraction: f32,
    /// Smallest group of parallel hairs that is rejected.
    pub parallel_group_size: usize,
    /// Largest distance between the hairs of a parallel group.
    pub parallel_distance_px: f32,
    /// Largest angle between two hairs that are parallel.
    pub parallel_angle_deg: f32,
    /// Largest length ratio of two hairs in one parallel group.
    pub parallel_length_ratio: f32,
    /// Largest distance between two neighbors of a spot pattern.
    pub pattern_radius_px: f32,
    /// Spots up to this distance are fragments of one speck, not neighbors.
    pub pattern_min_gap_px: f32,
    /// Area of a similar neighbor, as a ratio to the area of the spot.
    pub pattern_area_ratio: RangeInclusive<f32>,
    /// Peak of a similar neighbor, as a ratio to the peak of the spot.
    pub pattern_peak_ratio: RangeInclusive<f32>,
    /// Smallest number of similar neighbors of a spot in a pattern.
    pub pattern_min_neighbors: usize,
    /// Largest difference between the spacing of a spot and the median
    /// spacing of its group, as a part of the median, in a pattern.
    pub pattern_spacing_tolerance: f32,
    /// Part of a group that must have the median spacing in a pattern. It
    /// is almost all of a grid, but only about 0.15 of random points.
    pub pattern_regular_share: f32,
    /// Part of the scored regions that must fail because of texture to
    /// flag a frame with high texture.
    pub high_texture_fraction: f32,
    /// Advance of one step of the line tracer.
    pub trace_step_px: f32,
    /// Length of the segment whose mean z the line tracer measures.
    pub trace_segment_px: f32,
    /// Largest side shift of the segment end in one step of the tracer.
    pub trace_max_shift_px: f32,
    /// Distances of the parallel segments that give the background of the
    /// tracer: from the inner to the outer value, on both sides.
    pub trace_background_px: [f32; 2],
    /// Smallest gain of the traced segment over the background median, in
    /// robust spreads of the background.
    pub trace_min_gain: f32,
    /// Steps in a row that may fail before the tracer stops. The steps
    /// between two good steps join the line (a gap, or a crossing of trees).
    pub trace_max_misses: usize,
    /// Largest change of direction of a traced line from its end.
    pub trace_max_turn_deg: f32,
    /// Largest density difference between the two sides of a traced
    /// segment, as a part of its contrast: a hair has the same density on
    /// both sides, an image edge does not.
    pub trace_max_asymmetry: f32,
}

impl Default for DetectParams {
    fn default() -> Self {
        Self {
            noise_block_px: 32,
            noise_bins: 16,
            background_radius_quarter_px: 5.0,
            spot_radii_px: [3.0, 6.0, 10.0, 16.0],
            spot_z_high: 6.0,
            spot_z_low: 3.5,
            line_scales_half_px: [1.0, 2.0, 3.5, 6.0],
            line_z_high: 5.0,
            line_z_low: 3.0,
            line_full_res: false,
            oriented_max_angle_deg: 15.0,
            oriented_length_px: 62.0,
            min_area_px: 4.0,
            max_spot_area_px: 900.0,
            max_dust_elongation: 3.0,
            hair_min_length_px: 60.0,
            scratch_min_length_px: 100.0,
            scratch_max_fit_residual_px: 1.5,
            feature_box_min_px: 32.0,
            texture_radius_px: 3.0,
            short_line_length_px: 300.0,
            full_line_length_px: 1000.0,
            context_reach_px: 10.0,
            neutrality_c_max: 0.35,
            axis_full_deg: 3.0,
            axis_zero_deg: 15.0,
            accept_threshold: 0.5,
            star_field_density_per_mp: 30.0,
            star_cell_px: 512.0,
            star_low_density_fraction: 0.3,
            parallel_group_size: 3,
            parallel_distance_px: 20.0,
            parallel_angle_deg: 10.0,
            parallel_length_ratio: 3.0,
            pattern_radius_px: 200.0,
            pattern_min_gap_px: 12.0,
            pattern_area_ratio: 0.6..=1.65,
            pattern_peak_ratio: 0.7..=1.45,
            pattern_min_neighbors: 8,
            pattern_spacing_tolerance: 0.1,
            pattern_regular_share: 0.8,
            high_texture_fraction: 0.4,
            trace_step_px: 32.0,
            trace_segment_px: 64.0,
            trace_max_shift_px: 3.0,
            trace_background_px: [12.0, 40.0],
            trace_min_gain: 4.0,
            trace_max_misses: 2,
            trace_max_turn_deg: 20.0,
            trace_max_asymmetry: 0.5,
        }
    }
}

impl DetectParams {
    /// The default parameters with the rule for repeated spots off: no spot
    /// has enough neighbors.
    #[cfg(any(test, feature = "test-utils"))]
    pub(crate) fn without_pattern_rule() -> Self {
        Self {
            pattern_min_neighbors: usize::MAX,
            ..Self::default()
        }
    }

    /// Side of the noise blocks at `scale`.
    pub(crate) fn scaled_noise_block(&self, scale: f32) -> usize {
        scaled_px(self.noise_block_px as f32, scale).max(MIN_NOISE_BLOCK_PX)
    }

    /// Hessian scales of the line filter at `scale`, at half resolution.
    pub(crate) fn scaled_line_scales(&self, scale: f32) -> [f32; 4] {
        self.line_scales_half_px
            .map(|half_px| scaled_length(half_px, scale).max(MIN_LINE_SCALE_HALF_PX))
    }

    /// Smallest region area at `scale`.
    pub(crate) fn scaled_min_area(&self, scale: f32) -> f32 {
        scaled_area(self.min_area_px, scale).max(MIN_REGION_AREA_PX)
    }
}

/// A pixel parameter scaled and rounded to whole pixels, at least 1.
pub(crate) fn scaled_px(value: f32, scale: f32) -> usize {
    (scaled_length(value, scale).round() as usize).max(1)
}

/// A pixel length scaled without rounding.
pub(crate) fn scaled_length(value: f32, scale: f32) -> f32 {
    value * scale
}

/// A pixel area scaled with the square of `scale`.
pub(crate) fn scaled_area(value: f32, scale: f32) -> f32 {
    value * scale * scale
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scale_is_one_at_24_megapixels() {
        assert_eq!(PixelScale::from_scan_size(6000, 4000).factor(), 1.0);
    }

    #[test]
    fn scale_of_60_megapixels_is_about_1_58() {
        let scale = PixelScale::from_scan_size(9504, 6336).factor();
        assert!((scale - 1.58).abs() < 0.01, "scale {scale}");
    }

    #[test]
    fn scale_is_one_at_the_reference_px_per_mm() {
        let scale = PixelScale::from_px_per_mm(166.7).factor();
        assert!((scale - 1.0).abs() < 0.001, "scale {scale}");
    }

    #[test]
    fn scale_stays_in_its_limits() {
        assert_eq!(PixelScale::from_px_per_mm(1.0).factor(), 0.25);
        assert_eq!(PixelScale::from_px_per_mm(10_000.0).factor(), 4.0);
        assert_eq!(PixelScale::from_scan_size(60, 40).factor(), 0.25);
        assert_eq!(PixelScale::from_scan_size(60_000, 40_000).factor(), 4.0);
    }

    #[test]
    fn floors_hold_at_the_smallest_scale() {
        let params = DetectParams::default();
        assert_eq!(params.scaled_noise_block(0.25), 16);
        assert_eq!(params.scaled_line_scales(0.25), [0.7, 0.7, 0.875, 1.5]);
        assert_eq!(params.scaled_min_area(0.25), 2.0);
    }

    #[test]
    fn floors_do_not_act_at_the_reference_scale() {
        let params = DetectParams::default();
        assert_eq!(params.scaled_noise_block(1.0), params.noise_block_px);
        assert_eq!(params.scaled_line_scales(1.0), params.line_scales_half_px);
        assert_eq!(params.scaled_min_area(1.0), params.min_area_px);
    }

    #[test]
    fn scaled_px_is_at_least_one_pixel() {
        assert_eq!(scaled_px(3.0, 0.1), 1);
        assert_eq!(scaled_px(16.0, 1.58), 25);
    }
}
