//! Tuning parameters of the frame detection.

use serde::{Deserialize, Serialize};

/// Parameters of the frame detection.
///
/// The roll settings store this type. A missing field takes its default, so
/// a settings file that sets only some fields stays valid.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DetectParams {
    /// Long side of the detection proxy, in pixels.
    pub proxy_long_side: usize,
    /// Sigma of the Gaussian blur of the density proxy, in proxy pixels.
    pub blur_sigma: f32,
    /// Smallest valid inward gradient (`G_min`), in density per proxy pixel.
    pub min_gradient: f32,
    /// Largest per-channel density distance of a rebate pixel to the film base.
    pub rebate_tolerance: f32,
    /// Dilation of the holder mask, in proxy pixels.
    pub holder_dilation: usize,
    /// Number of scan lines on each side.
    pub scan_lines_per_side: usize,
    /// Start of the scan line range, as a fraction of the side length.
    pub scan_line_start: f32,
    /// End of the scan line range, as a fraction of the side length.
    pub scan_line_end: f32,
    /// Half width of the edge search window, in proxy pixels.
    pub edge_search_window: usize,
    /// Widest rebate that the first-pass edge search covers, as a fraction of
    /// the proxy size along the scan lines. The search also adds the edge
    /// shift of a frame at the largest rotation.
    pub edge_search_depth: f32,
    /// Largest number of edge candidates of one scan line.
    pub candidates_per_scan_line: usize,
    /// Half width of the second-pass search window, as a fraction of the
    /// proxy size along the scan lines.
    pub second_pass_window: f32,
    /// Smallest density difference between the holder and the rebate of a
    /// slide, below which the two are not separated.
    pub holder_separation: f32,
    /// Negatives: smallest ratio of the backlight level to the reference
    /// level (the film base). Real backlight is 3.5–6 times the film base, and
    /// a high factor keeps a reference that falls inside the image area below
    /// the film base.
    pub backlight_factor: f32,
    /// Slides: smallest ratio of the backlight level to the reference level
    /// (the image highlights, which are close to the backlight).
    pub slide_backlight_factor: f32,
    /// Number of RANSAC iterations of the line fit.
    pub ransac_iterations: usize,
    /// Largest distance of a RANSAC inlier to the line, in proxy pixels.
    pub ransac_inlier_distance: f32,
    /// Smallest inlier ratio of a side that is not weak.
    pub min_inlier_ratio: f32,
    /// Largest absolute rotation angle, in degrees. The line fit also uses it
    /// as the angle gate relative to the scan axes.
    pub max_rotation_deg: f32,
    /// Largest angle difference of an accepted side line to the frame angle,
    /// in degrees (the sides of the image area are at 90° to each other).
    pub rectangle_tolerance_deg: f32,
    /// Inner margin of the crop, as a fraction of the crop size.
    pub inner_margin: f32,
    /// Largest relative difference to the expected aspect ratio.
    pub aspect_tolerance: f32,
    /// Frames with a lower confidence get the "Check" badge.
    pub check_confidence: f32,
    /// Roll outlier limit, as a multiple of the median absolute deviation.
    pub outlier_mad_factor: f32,
}

impl Default for DetectParams {
    fn default() -> Self {
        Self {
            proxy_long_side: 1000,
            blur_sigma: 1.5,
            min_gradient: 0.02,
            rebate_tolerance: 0.08,
            holder_dilation: 3,
            scan_lines_per_side: 200,
            scan_line_start: 0.1,
            scan_line_end: 0.9,
            edge_search_window: 6,
            edge_search_depth: 0.25,
            candidates_per_scan_line: 4,
            second_pass_window: 0.02,
            holder_separation: 0.3,
            backlight_factor: 2.5,
            slide_backlight_factor: 1.5,
            ransac_iterations: 500,
            ransac_inlier_distance: 1.0,
            min_inlier_ratio: 0.4,
            max_rotation_deg: 7.0,
            rectangle_tolerance_deg: 0.5,
            inner_margin: 0.01,
            aspect_tolerance: 0.04,
            check_confidence: 0.6,
            outlier_mad_factor: 3.0,
        }
    }
}
