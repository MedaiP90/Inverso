//! The steps from a scan file to the final image of one frame.

use std::path::Path;
use std::sync::Arc;

use inverso_core::{
    BwSource, DEFAULT_BASE_PERCENTILE, DensityHistogram, FilmBase, FlatField, LinearImage, Matrix3,
    NegativeParams, NormRect, OutputColorSpace, OutputTransform, ToneLut, crop_rotate, density,
    downscale, frame_sample_in_rect, frame_sample_percentile, normalize, rotate_cw90,
};
use inverso_io::TiffOptions;
use inverso_project::{BwOutput, Frame, Roll};

use crate::error::{EngineError, FrameError};
use crate::params::{effective_params, frame_curve, frame_end_points};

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

/// Reads the flat-field photo at `path`.
pub(crate) fn load_flat_field(path: &Path) -> Result<FlatField, EngineError> {
    let photo = inverso_io::decode(path).map_err(EngineError::FlatFieldDecode)?;
    FlatField::from_image(&photo.camera_image.image).map_err(EngineError::FlatField)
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
    /// Scan exposure from the file metadata, if it has one.
    pub exposure: Option<f32>,
}

impl FrameStats {
    /// Brings the proxy and the film base sample to the reference exposure
    /// of the roll.
    pub fn normalize_exposure(&mut self, reference: Option<f32>) {
        let gain = exposure_gain(reference, self.exposure);
        if gain != 1.0 {
            self.proxy = self.proxy.scaled(gain);
            self.base_sample = self.base_sample.map(|value| value * gain);
        }
    }
}

/// Factor that brings a scan to the reference exposure of the roll, or 1.0
/// if one of the two is not known.
pub(crate) fn exposure_gain(reference: Option<f32>, exposure: Option<f32>) -> f32 {
    match (reference, exposure) {
        (Some(reference), Some(exposure)) => reference / exposure,
        _ => 1.0,
    }
}

/// Median of the known scan exposures, or `None` if no scan has one.
pub(crate) fn reference_exposure<'a>(stats: impl Iterator<Item = &'a FrameStats>) -> Option<f32> {
    let mut exposures: Vec<f32> = stats.filter_map(|frame| frame.exposure).collect();
    if exposures.is_empty() {
        return None;
    }
    exposures.sort_by(f32::total_cmp);
    Some(exposures[exposures.len() / 2])
}

/// Decodes a frame and keeps only a small corrected copy and its film
/// base sample, so the full-size data is freed at once.
pub(crate) fn frame_stats(
    base_rect: Option<NormRect>,
    flat: Option<&FlatField>,
    frame: &Frame,
    proxy_long_side: usize,
) -> Result<FrameStats, FrameError> {
    let decoded = inverso_io::decode(&frame.source)?;
    let exposure = decoded.source_info.exposure;
    // The flat field is smooth, so it is applied after the downscale, at a
    // fraction of the cost.
    let mut proxy = downscale(&decoded.camera_image.image, proxy_long_side);
    let camera_to_xyz = decoded.camera_image.camera_to_xyz;
    drop(decoded);
    if let Some(flat) = flat {
        proxy = flat.apply(&proxy)?;
    }
    let base_sample = match base_rect {
        Some(rect) => frame_sample_in_rect(&proxy, rect),
        None => frame_sample_percentile(&proxy, DEFAULT_BASE_PERCENTILE),
    };
    Ok(FrameStats {
        base_sample,
        proxy,
        camera_to_xyz,
        exposure,
    })
}

/// Cuts the crop of `frame` (see [`effective_params`]) from `image`, a full scan
/// at any scale. A crop that is taller than it is wide turns 90° clockwise,
/// so the long side is horizontal.
pub(crate) fn crop_frame(roll: &Roll, frame: &Frame, image: LinearImage) -> LinearImage {
    let image = match effective_params(roll, frame).crop {
        Some((rect, angle_deg)) => crop_rotate(&image, rect, angle_deg),
        None => image,
    };
    if image.height() > image.width() {
        rotate_cw90(&image)
    } else {
        image
    }
}

/// Camera value of the conversion of a B&W roll; `None` for color film.
pub(crate) fn bw_source(roll: &Roll) -> Option<BwSource> {
    roll.film.is_gray().then_some(roll.bw_source)
}

/// Negative values of the conversion of `frame`: the manual film base of the
/// frame, else the automatic one of `params`, and the end points of
/// [`frame_end_points`] moved by the corrections of the frame.
pub(crate) fn frame_negative(
    roll: &Roll,
    frame: &Frame,
    params: &NegativeParams,
) -> NegativeParams {
    let effective = effective_params(roll, frame);
    let end_points = frame_end_points(roll, frame, params);
    NegativeParams {
        film_base: effective.film_base.unwrap_or(params.film_base),
        end_points: effective.corrections.shift_end_points(&end_points),
        ..*params
    }
}

/// Converts a flat-fielded, cropped, and resized scan to the final image:
/// encoded output values in 0.0–1.0. With `bw`, the conversion uses only
/// that gray value and the image has three equal channels. With
/// `histogram`, the densities of the scan are also added to it.
pub(crate) fn convert(
    params: &NegativeParams,
    curve: &ToneLut,
    image: &LinearImage,
    camera_to_xyz: Matrix3,
    bw: Option<BwSource>,
    histogram: Option<&mut DensityHistogram>,
) -> LinearImage {
    let density = negative_density(image, &params.film_base, camera_to_xyz, bw);
    if let Some(histogram) = histogram {
        histogram.add(&density);
    }
    let normalized = normalize(&density, &params.end_points);
    let transform = match bw {
        Some(_) => OutputTransform::gray(OUTPUT_SPACE),
        None => OutputTransform::new(camera_to_xyz, OUTPUT_SPACE),
    };
    transform.render(&normalized, curve)
}

/// Density of a linear camera RGB image with the film base `base`; with
/// `bw`, the density of its gray value.
pub(crate) fn negative_density(
    image: &LinearImage,
    base: &FilmBase,
    camera_to_xyz: Matrix3,
    bw: Option<BwSource>,
) -> LinearImage {
    match bw {
        Some(source) => density(&source.to_gray(image, camera_to_xyz), base),
        None => density(image, base),
    }
}

/// Everything that the conversion of a frame needs from an analyzed roll.
pub(crate) struct Pipeline<'a> {
    roll: &'a Roll,
    params: NegativeParams,
    flat: Option<Arc<FlatField>>,
}

impl<'a> Pipeline<'a> {
    /// Prepares the conversion with the flat field of the roll. An analysis
    /// of another film type (color for a B&W roll, or the reverse) counts as
    /// no analysis.
    pub fn new(roll: &'a Roll, flat: Option<Arc<FlatField>>) -> Result<Self, EngineError> {
        let params = roll
            .negative
            .filter(|params| params.film_base.is_gray() == roll.film.is_gray())
            .ok_or(EngineError::NotAnalyzed)?;
        Ok(Self { roll, params, flat })
    }

    /// Returns the frame at `index`, or an error if there is none.
    pub fn frame(&self, index: usize) -> Result<&'a Frame, EngineError> {
        frame_at(self.roll, index)
    }

    /// Converts one frame to the final image: encoded output values in
    /// 0.0–1.0, ready for the export. With `histogram`, the densities of the
    /// rendered frame are also added to it.
    pub fn develop(
        &self,
        frame: &Frame,
        size: RenderSize,
        histogram: Option<&mut DensityHistogram>,
    ) -> Result<Rendered, FrameError> {
        let decoded = inverso_io::decode(&frame.source)?;
        let camera_to_xyz = decoded.camera_image.camera_to_xyz;
        let gain = exposure_gain(self.params.reference_exposure, decoded.source_info.exposure);
        let mut image = decoded.camera_image.image;
        if let Some(flat) = &self.flat {
            image = flat.apply(&image)?;
        }
        let mut rendered = Rendered::new(crop_frame(self.roll, frame, image), size);
        // A film base with 1 / gain the light is the same as the image with
        // gain times the light, without a copy of the image.
        let frame_params = frame_negative(self.roll, frame, &self.params);
        let params = NegativeParams {
            film_base: frame_params.film_base.scaled(1.0 / gain),
            ..frame_params
        };
        rendered.image = convert(
            &params,
            &frame_curve(self.roll, frame).lut(),
            &rendered.image,
            camera_to_xyz,
            bw_source(self.roll),
            histogram,
        );
        Ok(rendered)
    }

    /// TIFF settings of the export: one gray channel for a B&W roll with
    /// the grayscale output.
    pub fn tiff_options(&self) -> TiffOptions {
        TiffOptions {
            gray: self.roll.film.is_gray() && self.roll.bw_output == BwOutput::Gray,
            ..TiffOptions::default()
        }
    }

    /// Input files of the frame, which the export must never replace.
    pub fn sources(&self, frame: &'a Frame) -> Vec<&'a std::path::Path> {
        std::iter::once(frame.source.as_path())
            .chain(self.roll.flat_field.as_deref())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use inverso_core::{Corrections, DensityRange, EndPoints};
    use inverso_project::{FilmFormat, FilmType};

    use super::*;

    #[test]
    fn frame_end_points_prefer_manual_then_the_frame_then_the_roll() {
        let params = NegativeParams {
            film_base: FilmBase::try_new([0.8, 0.5, 0.3]).unwrap(),
            end_points: EndPoints::Rgb([DensityRange::new(0.1, 2.0); 3]),
            reference_exposure: None,
        };
        let mut roll = Roll::new(
            FilmType::C41,
            FilmFormat::Mm35,
            vec![Frame::new(1, "1.raf"), Frame::new(2, "2.raf")],
        );
        let base = FilmBase::try_new([0.8, 0.5, 0.3]).unwrap();
        let manual = EndPoints::Rgb([DensityRange::new(0.2, 1.5); 3]);
        roll.frames[0].overrides.film_base = Some(base);
        roll.frames[1].overrides.film_base = Some(base);
        roll.frames[1].overrides.end_points = Some(manual);

        let rebased = frame_negative(&roll, &roll.frames[0], &params);
        let kept = frame_negative(&roll, &roll.frames[1], &params);

        assert_eq!(
            rebased.end_points,
            EndPoints::Rgb([DensityRange::new(0.0, 2.0); 3])
        );
        // The end points found with a manual base win over manual roll ones.
        roll.end_points = Some(manual);
        assert_eq!(
            frame_negative(&roll, &roll.frames[0], &params).end_points,
            rebased.end_points
        );
        roll.end_points = None;
        assert_eq!(kept.end_points, manual);
        roll.frames[0].overrides.film_base = None;
        assert_eq!(
            frame_negative(&roll, &roll.frames[0], &params).end_points,
            params.end_points
        );
        // The frame's own automatic end points replace the roll ones and
        // follow its film base too.
        roll.frames[0].auto_end_points = Some(EndPoints::Rgb([DensityRange::new(0.05, 1.2); 3]));
        assert_eq!(
            frame_negative(&roll, &roll.frames[0], &params).end_points,
            EndPoints::Rgb([DensityRange::new(0.05, 1.2); 3])
        );
        roll.frames[0].overrides.film_base = Some(base);
        assert_eq!(
            frame_negative(&roll, &roll.frames[0], &params).end_points,
            EndPoints::Rgb([DensityRange::new(0.0, 1.2); 3])
        );
    }

    #[test]
    fn frame_corrections_move_the_end_points() {
        let params = NegativeParams {
            film_base: FilmBase::try_new([0.8, 0.5, 0.3]).unwrap(),
            end_points: EndPoints::Rgb([DensityRange::new(0.1, 2.0); 3]),
            reference_exposure: None,
        };
        let mut roll = Roll::new(
            FilmType::C41,
            FilmFormat::Mm35,
            vec![Frame::new(1, "1.raf")],
        );
        roll.frames[0].overrides.exposure = Some(1.0);

        let shifted = frame_negative(&roll, &roll.frames[0], &params).end_points;

        let expected = Corrections {
            exposure: 1.0,
            ..Corrections::default()
        };
        assert_eq!(shifted, expected.shift_end_points(&params.end_points));
    }

    fn stats(exposure: Option<f32>, level: f32) -> FrameStats {
        FrameStats {
            base_sample: [level; 3],
            proxy: LinearImage::try_new(1, 1, vec![level; 3]).unwrap(),
            camera_to_xyz: Matrix3::IDENTITY,
            exposure,
        }
    }

    #[test]
    fn scans_with_auto_exposure_get_the_same_film_base_level() {
        // The same film base, scanned at 1/250 s and at 1/125 s.
        let mut frames = [
            stats(Some(0.004), 0.2),
            stats(Some(0.008), 0.4),
            stats(Some(0.004), 0.2),
        ];
        let reference = reference_exposure(frames.iter());
        assert_eq!(reference, Some(0.004));
        for frame in &mut frames {
            frame.normalize_exposure(reference);
            assert_eq!(frame.base_sample, [0.2; 3]);
            assert_eq!(frame.proxy.pixel(0, 0), Some([0.2; 3]));
        }
    }

    #[test]
    fn a_scan_without_exposure_is_not_scaled() {
        assert_eq!(exposure_gain(Some(0.004), None), 1.0);
        assert_eq!(exposure_gain(None, Some(0.004)), 1.0);
        assert_eq!(reference_exposure([stats(None, 0.2)].iter()), None);
    }
}
