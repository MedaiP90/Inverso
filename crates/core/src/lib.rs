//! Color pipeline math, shared image types, and processing parameters.

pub mod color;
pub mod flat_field;
pub mod image;
pub mod resample;

pub use color::Matrix3;
pub use flat_field::{FlatField, FlatFieldError};
pub use image::{CameraImage, ImageError, LinearImage};
pub use resample::{NormRect, crop_rotate, downscale};
