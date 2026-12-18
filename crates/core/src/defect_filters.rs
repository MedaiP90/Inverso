//! Interface of the filter steps of the defect detection (background,
//! z-maps, spot top-hat, Hessian and oriented line filters) for another
//! processor, such as the GPU.
//!
//! The detector makes a [`FilterJob`] from the combined density and its
//! noise model, and a [`DefectFilters`] backend gives back the
//! [`FilterPlanes`]. The regions and the score stay with the detector. The
//! CPU detector is the reference: a backend must give the same planes
//! within a small tolerance.

/// Single-channel image, row-major.
#[derive(Clone, Debug, PartialEq)]
pub struct FilterPlane {
    pub width: usize,
    pub height: usize,
    pub data: Vec<f32>,
}

/// An octagon structuring element as the Minkowski sum of four lines:
/// horizontal and vertical half lines of `straight` pixels, and diagonal
/// half lines of `diagonal` pixels.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct OctagonLines {
    pub straight: usize,
    pub diagonal: usize,
}

impl OctagonLines {
    /// Largest offset in x or y.
    pub fn extent(self) -> usize {
        self.straight + 2 * self.diagonal
    }
}

/// Parameters of the oriented line filter: the mean of the z-map along
/// short segments near the film axis, minus the means of the side bands.
#[derive(Clone, Debug, PartialEq)]
pub struct OrientedFilter {
    /// The film axis is horizontal (else vertical).
    pub horizontal_axis: bool,
    /// Columns along the axis averaged into one before the filter.
    pub axis_step: usize,
    /// Columns of each half segment (after the averaging), without the center.
    pub half_length: usize,
    /// Segment slopes in rows across per averaged column. The first slope
    /// is 0: it also gives the noise unit of each band width.
    pub slopes: Vec<f32>,
    /// Half widths of the line band, in rows.
    pub band_half_widths: [usize; 2],
    /// Empty rows between the line band and each side band.
    pub side_gap: usize,
    /// Smallest share of a segment inside the image.
    pub min_inside: f32,
    /// Largest `|z|` of one pixel in the means.
    pub clip_z: f32,
    /// Rows at the image edges along the axis without a response.
    pub edge_rows: usize,
    /// Rows across the axis in which a stronger response of the other
    /// polarity removes a response.
    pub opposite_reach: usize,
}

/// One run of the filter steps. Pixel lists are (x, y) positions.
pub struct FilterJob<'a> {
    /// Combined density `D_w`, `width` × `height` values.
    pub d_w: &'a [f32],
    pub width: usize,
    pub height: usize,
    /// Noise `σ_w` of the combined density at a background level.
    pub sigma_w: &'a (dyn Fn(f32) -> f32 + Sync),
    /// Pixels of the flat noise blocks (every second pixel), at full
    /// resolution.
    pub flat_samples: &'a [(usize, usize)],
    /// The same blocks at the resolution of the line filters.
    pub work_samples: &'a [(usize, usize)],
    /// Downscale factor of the background.
    pub background_factor: usize,
    /// Radius of the median background, in background pixels.
    pub median_radius: usize,
    /// Octagon of the morphological background.
    pub background_octagon: OctagonLines,
    /// Octagon of the spot top-hat.
    pub spot_octagon: OctagonLines,
    /// Longest exact flood path of the top-hat reconstruction, in pixels.
    pub spot_reach: usize,
    /// Downscale factor of the line filters.
    pub line_factor: usize,
    /// Gaussian `σ` of each Hessian scale, in pixels of the line filters.
    pub line_scales: &'a [f32],
    pub oriented: &'a OrientedFilter,
}

/// The results of a [`FilterJob`]. Each pair holds the density-up
/// polarity (sign +1) first and the density-down polarity (sign -1) second.
#[derive(Clone, Debug, PartialEq)]
pub struct FilterPlanes {
    /// Median background, at the background resolution.
    pub median: FilterPlane,
    /// Morphological background of each polarity, at the background resolution.
    pub morphology: [FilterPlane; 2],
    /// Noise `σ_w` at the background level of each pixel, times the grain factor.
    pub sigma: FilterPlane,
    /// The robust spread of the residual on the flat blocks in units of
    /// the uncalibrated `σ_w`; at least 1.
    pub grain_factor: f32,
    /// Residual of each polarity in units of `sigma`.
    pub z_maps: [FilterPlane; 2],
    /// Spot response of each polarity in units of `sigma`, before the hysteresis.
    pub spot_z: [FilterPlane; 2],
    /// Line response of each polarity at the line resolution, before the hysteresis.
    pub line_z: [FilterPlane; 2],
}

/// The Gaussian kernel reaches 3 `σ`.
const KERNEL_REACH: f32 = 3.0;

/// Normalized weights of a Gaussian blur kernel of `sigma` pixels, from
/// offset `-radius` to `+radius`.
pub fn gaussian_weights(sigma: f32) -> Vec<f32> {
    let radius = (KERNEL_REACH * sigma).ceil() as isize;
    let weights: Vec<f32> = (-radius..=radius)
        .map(|i| (-(i * i) as f32 / (2.0 * sigma * sigma)).exp())
        .collect();
    let total: f32 = weights.iter().sum();
    weights.iter().map(|w| w / total).collect()
}

/// Error of a [`DefectFilters`] backend.
pub type FilterError = Box<dyn std::error::Error + Send + Sync>;

/// A processor that runs the filter steps of the defect detection.
pub trait DefectFilters: Sync {
    /// Runs `job`.
    ///
    /// # Errors
    ///
    /// Returns an error if the backend fails; the detector then uses the CPU.
    fn run(&self, job: &FilterJob) -> Result<FilterPlanes, FilterError>;
}
