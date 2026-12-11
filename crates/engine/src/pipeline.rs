//! The steps from a scan file to the final image of one frame.

use inverso_core::{
    C41Params, DEFAULT_BASE_PERCENTILE, FlatField, LinearImage, Matrix3, OutputColorSpace,
    OutputTransform, ToneLut, crop_rotate, density, downscale, frame_sample_in_rect,
    frame_sample_percentile, normalize, rotate_cw90,
};
use inverso_project::{Frame, Roll};

use crate::error::{EngineError, FrameError};

/// Size of a rendered image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RenderSize {
    /// The full resolution of the scan, after the crop.
    Full,
    /// Downscaled so that the long side is at most this many pixels.
    LongSide(usize),
}

/// A rendered image and the size of the same view at full resolution, so a
/// viewer can show a downscaled image at its true scale.
#[derive(Clone, Debug, PartialEq)]
pub struct Rendered {
    pub image: LinearImage,
    pub full_width: usize,
    pub full_height: usize,
}

impl Rendered {
    /// Downscales `full` to `size` and keeps the size of `full`.
    pub(crate) fn new(full: LinearImage, size: RenderSize) -> Self {
        let (full_width, full_height) = (full.width(), full.height());
        let image = match size {
            RenderSize::Full => full,
            RenderSize::LongSide(long_side) => downscale(&full, long_side),
        };
        Self {
            image,
            full_width,
            full_height,
        }
    }
}

/// Output color space until the export settings exist.
pub(crate) const OUTPUT_SPACE: OutputColorSpace = OutputColorSpace::Srgb;

/// Reads the flat-field photo of the roll, if it has one.
pub(crate) fn load_flat_field(roll: &Roll) -> Result<Option<FlatField>, EngineError> {
    let Some(path) = &roll.flat_field else {
        return Ok(None);
    };
    let photo = inverso_io::decode(path).map_err(EngineError::FlatFieldDecode)?;
    FlatField::from_image(&photo.camera_image.image)
        .map(Some)
        .map_err(EngineError::FlatField)
}

/// Returns the frame of `roll` at `index`, or an error if there is none.
pub(crate) fn frame_at(roll: &Roll, index: usize) -> Result<&Frame, EngineError> {
    roll.frames.get(index).ok_or(EngineError::FrameIndex {
        index,
        count: roll.frames.len(),
    })
}

/// Statistics of one frame for the roll analysis.
pub(crate) struct FrameStats {
    /// Film base sample of the full frame, from the film base area or a
    /// high percentile.
    pub base_sample: [f32; 3],
    /// Downscaled full frame after the flat field, for the detection and
    /// the density histogram.
    pub proxy: LinearImage,
    /// Color matrix of the scan, for the thumbnails.
    pub camera_to_xyz: Matrix3,
}

/// Decodes a frame and keeps only a small corrected copy and its film
/// base sample, so the full-size data is freed at once.
pub(crate) fn frame_stats(
    roll: &Roll,
    flat: Option<&FlatField>,
    frame: &Frame,
    proxy_long_side: usize,
) -> Result<FrameStats, FrameError> {
    let decoded = inverso_io::decode(&frame.source)?;
    // The flat field is smooth, so it is applied after the downscale, at a
    // fraction of the cost.
    let mut proxy = downscale(&decoded.camera_image.image, proxy_long_side);
    let camera_to_xyz = decoded.camera_image.camera_to_xyz;
    drop(decoded);
    if let Some(flat) = flat {
        proxy = flat.apply(&proxy)?;
    }
    let base_sample = match roll.film_base_rect {
        Some(rect) => frame_sample_in_rect(&proxy, rect),
        None => frame_sample_percentile(&proxy, DEFAULT_BASE_PERCENTILE),
    };
    Ok(FrameStats {
        base_sample,
        proxy,
        camera_to_xyz,
    })
}

/// Cuts the crop of `frame` (manual or detected) from `image`, a full scan
/// at any scale. A crop that is taller than it is wide turns 90° clockwise,
/// so the long side is horizontal.
pub(crate) fn crop_frame(roll: &Roll, frame: &Frame, image: LinearImage) -> LinearImage {
    let image = match roll.frame_crop(frame) {
        Some((rect, angle_deg)) => crop_rotate(&image, rect, angle_deg),
        None => image,
    };
    if image.height() > image.width() {
        rotate_cw90(&image)
    } else {
        image
    }
}

/// Converts a flat-fielded, cropped, and resized scan to the final image:
/// encoded output values in 0.0–1.0.
pub(crate) fn convert(
    params: &C41Params,
    curve: &ToneLut,
    image: &LinearImage,
    camera_to_xyz: Matrix3,
) -> LinearImage {
    let normalized = normalize(&density(image, &params.film_base), &params.end_points);
    OutputTransform::new(camera_to_xyz, OUTPUT_SPACE).render(&normalized, curve)
}

/// Everything that the conversion of a frame needs from an analyzed roll.
pub(crate) struct Pipeline<'a> {
    roll: &'a Roll,
    params: C41Params,
    flat: Option<FlatField>,
    curve: ToneLut,
}

impl<'a> Pipeline<'a> {
    /// Prepares the conversion. It reads the flat-field photo.
    pub fn new(roll: &'a Roll) -> Result<Self, EngineError> {
        let params = roll.c41.ok_or(EngineError::NotAnalyzed)?;
        Ok(Self {
            roll,
            params,
            flat: load_flat_field(roll)?,
            curve: roll.curve.lut(),
        })
    }

    /// Returns the frame at `index`, or an error if there is none.
    pub fn frame(&self, index: usize) -> Result<&'a Frame, EngineError> {
        frame_at(self.roll, index)
    }

    /// Converts one frame to the final image: encoded output values in
    /// 0.0–1.0, ready for the export.
    pub fn develop(&self, frame: &Frame, size: RenderSize) -> Result<Rendered, FrameError> {
        let decoded = inverso_io::decode(&frame.source)?;
        let camera_to_xyz = decoded.camera_image.camera_to_xyz;
        let mut image = decoded.camera_image.image;
        if let Some(flat) = &self.flat {
            image = flat.apply(&image)?;
        }
        let mut rendered = Rendered::new(crop_frame(self.roll, frame, image), size);
        rendered.image = convert(&self.params, &self.curve, &rendered.image, camera_to_xyz);
        Ok(rendered)
    }

    /// Input files of the frame, which the export must never replace.
    pub fn sources(&self, frame: &'a Frame) -> Vec<&'a std::path::Path> {
        std::iter::once(frame.source.as_path())
            .chain(self.roll.flat_field.as_deref())
            .collect()
    }
}
