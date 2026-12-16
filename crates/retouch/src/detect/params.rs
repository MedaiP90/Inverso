//! Parameters of the defect detector.

/// Pixel count of the reference scan that the pixel parameters are for.
const REFERENCE_PIXELS: f64 = 24.0e6;

/// Parameters of the candidate steps. All pixel values are for a 24 MP
/// scan; [`pixel_scale`] adapts them to other scan sizes.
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
        }
    }
}

/// Factor for the pixel parameters: `sqrt(megapixels / 24)`.
///
/// It uses the size of the full scan, not of the image that the detector
/// gets: a crop or a test tile has the grain and dust size of its scan.
pub(crate) fn pixel_scale(scan_width: usize, scan_height: usize) -> f32 {
    ((scan_width as f64 * scan_height as f64) / REFERENCE_PIXELS).sqrt() as f32
}

/// A pixel parameter scaled and rounded to whole pixels, at least 1.
pub(crate) fn scaled_px(value: f32, scale: f32) -> usize {
    ((value * scale).round() as usize).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pixel_scale_is_one_at_24_megapixels() {
        assert_eq!(pixel_scale(6000, 4000), 1.0);
    }

    #[test]
    fn pixel_scale_of_60_megapixels_is_about_1_58() {
        let scale = pixel_scale(9504, 6336);
        assert!((scale - 1.58).abs() < 0.01, "scale {scale}");
    }

    #[test]
    fn scaled_px_is_at_least_one_pixel() {
        assert_eq!(scaled_px(3.0, 0.1), 1);
        assert_eq!(scaled_px(16.0, 1.58), 25);
    }
}
