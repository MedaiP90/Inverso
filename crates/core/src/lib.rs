//! Color pipeline math, shared image types, and processing parameters.

pub mod c41;
pub mod color;
pub mod corrections;
pub mod density;
pub mod film_base;
pub mod flat_field;
pub mod image;
pub mod output;
pub mod resample;
#[cfg(any(test, feature = "test-utils"))]
pub mod test_utils;
pub mod tone_curve;

pub use c41::C41Params;
pub use color::Matrix3;
pub use corrections::{Corrections, EXPOSURE_RANGE, WHITE_BALANCE_RANGE};
pub use density::{
    DensityError, DensityHistogram, DensityRange, EndPointPercentiles, density, normalize,
};
pub use film_base::{
    DEFAULT_BASE_PERCENTILE, FAR_BASE_DENSITY, FilmBase, FilmBaseError, frame_sample_in_rect,
    frame_sample_percentile,
};
pub use flat_field::{FlatField, FlatFieldError};
pub use image::{CHANNELS, CameraImage, ImageError, LinearImage};
pub use output::{OutputColorSpace, OutputTransform};
pub use resample::{NormRect, crop_rotate, downscale, rotate_cw90};
pub use tone_curve::{CurvePoint, FilmicCurve, ToneCurve, ToneLut};
