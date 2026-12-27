//! The preview conversion of a digital photo with the LUT of a film and a
//! paper. This crate gets the LUT as plain values, because it does not know
//! the film simulation.

use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use inverso_core::{CHANNELS, Matrix3};

use crate::context::GpuError;
use crate::pixels::vec4;

/// The conversion of a digital photo to the encoded picture, for
/// [`ViewPipeline::convert_print`](crate::ViewPipeline::convert_print).
#[derive(Clone, Debug)]
pub struct PrintConversion {
    /// Camera RGB to the light on the film. It contains the exposure and the
    /// white balance.
    pub camera_to_light: Matrix3,
    /// Encoded colors as interleaved RGB. Blue changes first, then green, then
    /// red. The pipeline copies them to the GPU only when this is another
    /// `Arc`, so use the same `Arc` for the same colors.
    pub colors: Arc<[f32]>,
    /// LUT points on each of the three axes.
    pub points: usize,
    /// ACEScct values of the first and the last point of each axis.
    pub axis: (f32, f32),
}

impl PrintConversion {
    /// Checks that the LUT has the size that the shader reads.
    pub(crate) fn check(&self) -> Result<(), GpuError> {
        let expected = self.points.checked_pow(3).map(|count| count * CHANNELS);
        if self.points < 2 || expected != Some(self.colors.len()) {
            return Err(GpuError::Job(format!(
                "a LUT with {} points per side and {} values",
                self.points,
                self.colors.len()
            )));
        }
        Ok(())
    }

    /// The colors in the layout of the shader, which has no array of `vec3`
    /// without gaps.
    pub(crate) fn texels(&self) -> Vec<[f32; 4]> {
        let (colors, _) = self.colors.as_chunks::<CHANNELS>();
        colors.iter().copied().map(vec4).collect()
    }

    /// Size of [`Self::texels`] in bytes.
    pub(crate) fn texel_bytes(&self) -> u64 {
        (self.colors.len() / CHANNELS * size_of::<[f32; 4]>()) as u64
    }
}

/// The uniform of `print_view.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub(crate) struct PrintParams {
    camera_to_light: [[f32; 4]; 3],
    axis_start: f32,
    axis_scale: f32,
    points: u32,
    padding: u32,
}

impl PrintParams {
    pub(crate) fn new(conversion: &PrintConversion) -> Self {
        let (start, end) = conversion.axis;
        // A checked LUT is in memory, so its side is far below u32::MAX.
        let points = conversion.points as u32;
        Self {
            camera_to_light: conversion.camera_to_light.0.map(vec4),
            axis_start: start,
            axis_scale: (points - 1) as f32 / (end - start),
            points,
            padding: 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conversion(points: usize, values: usize) -> PrintConversion {
        PrintConversion {
            camera_to_light: Matrix3::IDENTITY,
            colors: vec![0.0; values].into(),
            points,
            axis: (0.0, 1.0),
        }
    }

    #[test]
    fn a_lut_with_a_wrong_size_is_an_error() {
        assert!(conversion(2, 24).check().is_ok());
        assert!(conversion(2, 23).check().is_err());
        assert!(conversion(3, 24).check().is_err());
        assert!(conversion(1, 3).check().is_err(), "one point has no cell");
        assert!(conversion(usize::MAX, 24).check().is_err());
    }
}
