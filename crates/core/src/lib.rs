//! Color pipeline math, shared image types, and processing parameters.

pub mod bw;
pub mod channels;
pub mod color;
pub mod color_shift;
pub mod corrections;
pub mod defect_filters;
pub mod defects;
pub mod density;
pub mod film_base;
pub mod film_type;
pub mod flat_field;
pub mod fringe;
pub mod image;
pub mod negative;
pub mod output;
pub mod print_settings;
pub mod resample;
pub mod robust;
pub mod slide;
#[cfg(any(test, feature = "test-utils"))]
pub mod test_utils;
pub mod tone_curve;

pub use bw::BwSource;
pub use channels::{EndPoints, PerChannel};
pub use color::Matrix3;
pub use color_shift::{Quartiles, ShiftStatistics, measure_patch_shifts};
pub use corrections::{Corrections, EXPOSURE_RANGE, WHITE_BALANCE_RANGE};
pub use defect_filters::{
    DefectFilters, FilterError, FilterJob, FilterPlane, FilterPlanes, OctagonLines, OrientedFilter,
    gaussian_weights,
};
pub use defects::{ClassSettings, DefectSettings, Sensitivity};
pub use density::{
    DensityError, DensityHistogram, DensityRange, EndPointPercentiles, MIN_TRANSMISSION, density,
    normalize,
};
pub use film_base::{
    DEFAULT_BASE_PERCENTILE, FAR_BASE_DENSITY, FilmBase, FilmBaseError, frame_sample_in_rect,
    frame_sample_percentile,
};
pub use film_type::FilmType;
pub use flat_field::{FlatField, FlatFieldError, MIN_FLAT_DIVISOR};
pub use fringe::remove_fringes;
pub use image::{CHANNELS, CameraImage, ImageError, LinearImage};
pub use negative::NegativeParams;
pub use output::{OutputColorSpace, OutputTransform, TransferCurve};
pub use print_settings::PrintSettings;
pub use resample::{
    ColorShift, CropGeometry, NormRect, crop_rotate, crop_with_geometry, downscale, orient,
    orient_pixels,
};
pub use robust::{MAD_TO_SIGMA, median_of, robust_sigma};
pub use slide::{
    MIN_SLIDE_VALUE, SLIDE_BLACK_PERCENTILE, gray_world, levels, log_values, rebase_slide_points,
    slide_end_points, slide_levels,
};
pub use tone_curve::{CurvePoint, FilmicCurve, ToneCurve, ToneLut};
