//! The steps from a scan file to the final image of one frame.

use std::cell::Cell;
use std::path::Path;
use std::sync::Arc;

use inverso_core::{
    BwSource, DEFAULT_BASE_PERCENTILE, DefectSettings, DensityError, DensityHistogram,
    EndPointPercentiles, EndPoints, FilmBase, FlatField, LinearImage, MIN_SLIDE_VALUE, Matrix3,
    NegativeParams, NormRect, OutputColorSpace, OutputTransform, SLIDE_BLACK_PERCENTILE, ToneLut,
    crop_rotate, density, downscale, frame_sample_in_rect, frame_sample_percentile, gray_world,
    levels, log_values, normalize, orient, slide_end_points,
};
use inverso_io::TiffOptions;
use inverso_project::{BwOutput, FilmType, Frame, Roll};
use inverso_retouch::{DefectMap, DustMask, FilmAxis, detect_defects, write_debug_images};

use crate::defects::{DefectCache, DefectKey, film_axis};
use crate::dust::{DustSpots, remove_dust};
use crate::engine::{Progress, Step};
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
    /// The dust spots of a converted frame; `None` for a negative.
    pub dust: Option<DustSpots>,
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
            dust: None,
        }
    }

    /// The same view after the mirror and the turn of `frame`: the full
    /// size turns with the image.
    fn oriented(self, roll: &Roll, frame: &Frame) -> Self {
        let params = effective_params(roll, frame);
        let quarter_turns = params.orientation.quarter_turns();
        let (full_width, full_height) = if quarter_turns % 2 == 1 {
            (self.full_height, self.full_width)
        } else {
            (self.full_width, self.full_height)
        };
        Self {
            image: orient(self.image, params.mirror, quarter_turns),
            full_width,
            full_height,
            dust: self.dust,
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
pub fn exposure_gain(reference: Option<f32>, exposure: Option<f32>) -> f32 {
    match (reference, exposure) {
        (Some(reference), Some(exposure)) => reference / exposure,
        _ => 1.0,
    }
}

/// Median of the known scan exposures, or `None` if no scan has one.
pub fn reference_exposure(exposures: impl Iterator<Item = Option<f32>>) -> Option<f32> {
    let mut exposures: Vec<f32> = exposures.flatten().collect();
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
    process: Process,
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
    let base_sample = process.usable_sample(match base_rect {
        Some(rect) => frame_sample_in_rect(&proxy, rect),
        None => frame_sample_percentile(&proxy, process.base_percentile()),
    });
    Ok(FrameStats {
        base_sample,
        proxy,
        camera_to_xyz,
        exposure,
    })
}

/// Cuts the crop of `frame` (see [`effective_params`]) from `image`, a full scan
/// at any scale. The crop keeps its shape: only the user turns a frame.
pub(crate) fn crop_frame(roll: &Roll, frame: &Frame, image: LinearImage) -> LinearImage {
    match effective_params(roll, frame).crop {
        Some((rect, angle_deg)) => crop_rotate(&image, rect, angle_deg),
        None => image,
    }
}

/// Mirrors and turns `image`, the converted frame, as the user set it.
/// This is the last step, so the analysis and the dust mask do not depend
/// on it, and a turned preview is the same as a new render.
pub(crate) fn orient_frame(roll: &Roll, frame: &Frame, image: LinearImage) -> LinearImage {
    let params = effective_params(roll, frame);
    orient(image, params.mirror, params.orientation.quarter_turns())
}

/// How the frames of a roll are converted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Process {
    /// Color negative: the density of each camera channel.
    Color,
    /// B&W negative: the density of one gray value.
    Gray(BwSource),
    /// Slide: linear levels between a black and a white point.
    Slide,
}

impl Process {
    /// The process of the film of `roll`.
    pub fn of(roll: &Roll) -> Self {
        match roll.film {
            FilmType::C41 => Self::Color,
            FilmType::Bw => Self::Gray(roll.bw_source),
            FilmType::E6 => Self::Slide,
        }
    }

    /// Percentile of a frame that gives its film base sample (the black
    /// point of a slide) when the roll has no film base area.
    pub fn base_percentile(self) -> f64 {
        match self {
            Self::Slide => SLIDE_BLACK_PERCENTILE,
            Self::Color | Self::Gray(_) => DEFAULT_BASE_PERCENTILE,
        }
    }

    /// `sample` as a film base sample. The black point of a slide can be
    /// scanner black, zero or below, so it gets a small positive floor.
    pub fn usable_sample(self, sample: [f32; 3]) -> [f32; 3] {
        match self {
            Self::Slide => sample.map(|value| value.max(MIN_SLIDE_VALUE)),
            Self::Color | Self::Gray(_) => sample,
        }
    }

    /// The values of a linear camera RGB image in the space of the end
    /// points: the density with the film base `base` for a negative (of the
    /// gray value for B&W), `log10` of the values for a slide.
    pub fn end_point_values(
        self,
        image: &LinearImage,
        base: &FilmBase,
        camera_to_xyz: Matrix3,
    ) -> LinearImage {
        match self {
            Self::Color => density(image, base),
            Self::Gray(source) => density(&source.to_gray(image, camera_to_xyz), base),
            Self::Slide => log_values(image),
        }
    }

    /// The automatic end points of a `histogram` of [`Process::end_point_values`]:
    /// both percentiles for a negative; for a slide the black point `base`
    /// and the high percentile as the white point.
    pub fn end_points(
        self,
        base: &FilmBase,
        histogram: &DensityHistogram,
        percentiles: EndPointPercentiles,
    ) -> Result<EndPoints, DensityError> {
        match self {
            Self::Slide => slide_end_points(base, histogram, percentiles.high),
            Self::Color | Self::Gray(_) => {
                Ok(base.values().like(histogram.end_points(percentiles)?))
            }
        }
    }
}

/// Conversion values of `frame`: the manual film base (black point) of the
/// frame, else the automatic one of `params`, and the end points of
/// [`frame_end_points`] moved by the corrections of the frame. A slide
/// frame with gray world gets the white points that make the midtones of
/// `image` neutral, before the corrections, so the fine white balance
/// still works on top of it.
pub(crate) fn frame_negative(
    roll: &Roll,
    frame: &Frame,
    params: &NegativeParams,
    image: &LinearImage,
) -> NegativeParams {
    let effective = effective_params(roll, frame);
    let end_points = frame_end_points(roll, frame, params);
    let end_points = match Process::of(roll) {
        Process::Slide if effective.gray_world => effective
            .corrections
            .shift_slide_points(&gray_world(image, &end_points)),
        Process::Slide => effective.corrections.shift_slide_points(&end_points),
        Process::Color | Process::Gray(_) => effective.corrections.shift_end_points(&end_points),
    };
    NegativeParams {
        film_base: effective.film_base.unwrap_or(params.film_base),
        end_points,
        ..*params
    }
}

/// Converts a flat-fielded, cropped, and resized scan to the final image:
/// encoded output values in 0.0–1.0. A B&W conversion uses only the gray
/// value, and the image has three equal channels. With `histogram`, the
/// values of the scan in the space of the end points are also added to it.
pub(crate) fn convert(
    params: &NegativeParams,
    curve: &ToneLut,
    image: &LinearImage,
    camera_to_xyz: Matrix3,
    process: Process,
    histogram: Option<&mut DensityHistogram>,
) -> LinearImage {
    let normalized = match process {
        // The slide levels need the linear values, so the log values are
        // made only for the histogram.
        Process::Slide => {
            if let Some(histogram) = histogram {
                histogram.add(&log_values(image));
            }
            levels(image, &params.end_points)
        }
        Process::Color | Process::Gray(_) => {
            let density = process.end_point_values(image, &params.film_base, camera_to_xyz);
            if let Some(histogram) = histogram {
                histogram.add(&density);
            }
            normalize(&density, &params.end_points)
        }
    };
    let transform = match process {
        Process::Gray(_) => OutputTransform::gray(OUTPUT_SPACE),
        Process::Color | Process::Slide => OutputTransform::new(camera_to_xyz, OUTPUT_SPACE),
    };
    transform.render(&normalized, curve)
}

/// The full-resolution crop of a scan after the flat field.
struct CroppedScan {
    image: LinearImage,
    /// Pixel size of the full scan.
    scan_size: (usize, usize),
    /// Exposure gain of the scan; see [`exposure_gain`].
    gain: f32,
    camera_to_xyz: Matrix3,
}

/// Everything that the conversion of a frame needs from an analyzed roll.
pub(crate) struct Pipeline<'a> {
    roll: &'a Roll,
    params: NegativeParams,
    flat: Option<Arc<FlatField>>,
    defects: &'a DefectCache,
}

/// The input of the defect detection of one frame (see
/// [`Pipeline::defect_scan`]).
#[derive(Clone, Debug)]
pub struct DefectScan {
    pub image: LinearImage,
    pub film_base: FilmBase,
    pub film_axis: FilmAxis,
    /// Size of the whole scan, which sets the pixel scale of the detector.
    pub scan_size: (usize, usize),
}

impl<'a> Pipeline<'a> {
    /// Prepares the conversion with the flat field of the roll and the
    /// cache of the detected defects. An analysis of another film type
    /// (color for a B&W roll, or the reverse) counts as no analysis.
    pub fn new(
        roll: &'a Roll,
        flat: Option<Arc<FlatField>>,
        defects: &'a DefectCache,
    ) -> Result<Self, EngineError> {
        let params = roll
            .negative
            .filter(|params| params.film_base.is_gray() == roll.film.is_gray())
            .ok_or(EngineError::NotAnalyzed)?;
        Ok(Self {
            roll,
            params,
            flat,
            defects,
        })
    }

    /// Returns the frame at `index`, or an error if there is none.
    pub fn frame(&self, index: usize) -> Result<&'a Frame, EngineError> {
        frame_at(self.roll, index)
    }

    /// Converts one frame to the final image: encoded output values in
    /// 0.0–1.0, ready for the export. Dust removal comes after the flat
    /// field and before the film base and the density. With `histogram`,
    /// the densities of the rendered frame are also added to it.
    /// `progress` gets [`Step::Defects`] when the render must wait for the
    /// defect detection (0 of 1) and when the detection ends (1 of 1).
    pub fn develop(
        &self,
        frame: &Frame,
        size: RenderSize,
        histogram: Option<&mut DensityHistogram>,
        progress: &dyn Fn(Progress),
    ) -> Result<Rendered, FrameError> {
        let CroppedScan {
            image,
            scan_size,
            gain,
            camera_to_xyz,
        } = self.cropped_scan(frame)?;
        let detected = self.detected_defects(frame, &image, scan_size, gain, progress);
        let rendered = Rendered::new(image, size);
        // Dust is repaired on the linear data at the rendered size: on the
        // proxy for a preview, at full resolution for the export.
        let mut rendered = remove_dust(self.roll, frame, scan_size, detected.as_deref(), rendered);
        let process = Process::of(self.roll);
        // A slide has no film base to scale, so the image gets the gain.
        if process == Process::Slide && gain != 1.0 {
            rendered.image = rendered.image.scaled(gain);
        }
        let frame_params = frame_negative(self.roll, frame, &self.params, &rendered.image);
        let params = match process {
            Process::Slide => frame_params,
            // A film base with 1 / gain the light is the same as the image
            // with gain times the light, without a copy of the image.
            Process::Color | Process::Gray(_) => NegativeParams {
                film_base: frame_params.film_base.scaled(1.0 / gain),
                ..frame_params
            },
        };
        rendered.image = convert(
            &params,
            &frame_curve(self.roll, frame).lut(),
            &rendered.image,
            camera_to_xyz,
            process,
            histogram,
        );
        Ok(rendered.oriented(self.roll, frame))
    }

    /// Decodes the scan of `frame`, applies the flat field, and cuts the
    /// crop at full resolution.
    fn cropped_scan(&self, frame: &Frame) -> Result<CroppedScan, FrameError> {
        let decoded = inverso_io::decode(&frame.source)?;
        let gain = exposure_gain(self.params.reference_exposure, decoded.source_info.exposure);
        let mut image = decoded.camera_image.image;
        if let Some(flat) = &self.flat {
            image = flat.apply(&image)?;
        }
        Ok(CroppedScan {
            scan_size: (image.width(), image.height()),
            image: crop_frame(self.roll, frame, image),
            gain,
            camera_to_xyz: decoded.camera_image.camera_to_xyz,
        })
    }

    /// The film base and the film axis that the detector needs for `image`,
    /// the cropped scan of `frame`. The film base is that of the scan
    /// before the exposure `gain`, so the densities match those of the
    /// conversion.
    fn defect_input(
        &self,
        frame: &Frame,
        image: &LinearImage,
        scan_size: (usize, usize),
        gain: f32,
    ) -> (FilmBase, FilmAxis) {
        let film_base = effective_params(self.roll, frame)
            .film_base
            .unwrap_or(self.params.film_base)
            .scaled(1.0 / gain);
        let axis = film_axis(self.roll.format, (image.width(), image.height()), scan_size);
        (film_base, axis)
    }

    /// The input of the defect detection of `frame`: its full-resolution
    /// crop after the flat field, with the film base and the film axis.
    pub fn defect_scan(&self, frame: &Frame) -> Result<DefectScan, FrameError> {
        let scan = self.cropped_scan(frame)?;
        let (film_base, film_axis) =
            self.defect_input(frame, &scan.image, scan.scan_size, scan.gain);
        Ok(DefectScan {
            image: scan.image,
            film_base,
            film_axis,
            scan_size: scan.scan_size,
        })
    }

    /// Runs the defect detection on `frame` with `settings` and writes its
    /// debug images to `folder`. The cache does not change.
    pub fn write_defect_debug_images(
        &self,
        frame: &Frame,
        settings: &DefectSettings,
        folder: &Path,
    ) -> Result<DefectMap, FrameError> {
        let scan = self.defect_scan(frame)?;
        write_debug_images(
            &scan.image,
            &scan.film_base,
            self.roll.film,
            scan.film_axis,
            scan.scan_size,
            settings,
            folder,
        )
        .map_err(|source| FrameError::DebugImages {
            path: folder.to_owned(),
            source,
        })
    }

    /// The defects of `frame` at full resolution, or `None` if its
    /// detection is off. `image` is the full-resolution crop after the flat
    /// field, `gain` the exposure gain of the scan. The detection never
    /// runs on a preview, because the grain and the small specks need all
    /// pixels; the cache keeps its result for the next renders. `progress`
    /// tells when the render waits for a detection; see [`Self::develop`].
    fn detected_defects(
        &self,
        frame: &Frame,
        image: &LinearImage,
        scan_size: (usize, usize),
        gain: f32,
        progress: &dyn Fn(Progress),
    ) -> Option<Arc<DustMask>> {
        let key = DefectKey::of(self.roll, frame)?;
        let settings = frame.overrides.defects?;
        let step = |done| Progress {
            step: Step::Defects,
            done,
            total: 1,
        };
        let missed = Cell::new(false);
        let mask = self.defects.get_or_detect(
            &key,
            || {
                missed.set(true);
                progress(step(0));
            },
            || {
                let (film_base, axis) = self.defect_input(frame, image, scan_size, gain);
                let map = detect_defects(
                    image,
                    &film_base,
                    self.roll.film,
                    axis,
                    scan_size,
                    &settings,
                );
                tracing::info!(
                    frame = frame.number,
                    regions = map.regions.len(),
                    flags = ?map.flags,
                    "defects detected"
                );
                map.dust_mask()
            },
        );
        if missed.get() {
            progress(step(1));
        }
        Some(mask)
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

    /// A one-pixel image for the conversion values that need no image.
    fn pixel() -> LinearImage {
        LinearImage::try_new(1, 1, vec![0.5; 3]).unwrap()
    }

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

        let rebased = frame_negative(&roll, &roll.frames[0], &params, &pixel());
        let kept = frame_negative(&roll, &roll.frames[1], &params, &pixel());

        assert_eq!(
            rebased.end_points,
            EndPoints::Rgb([DensityRange::new(0.0, 2.0); 3])
        );
        // The end points found with a manual base win over manual roll ones.
        roll.end_points = Some(manual);
        assert_eq!(
            frame_negative(&roll, &roll.frames[0], &params, &pixel()).end_points,
            rebased.end_points
        );
        roll.end_points = None;
        assert_eq!(kept.end_points, manual);
        roll.frames[0].overrides.film_base = None;
        assert_eq!(
            frame_negative(&roll, &roll.frames[0], &params, &pixel()).end_points,
            params.end_points
        );
        // The frame's own automatic end points replace the roll ones and
        // follow its film base too.
        roll.frames[0].auto_end_points = Some(EndPoints::Rgb([DensityRange::new(0.05, 1.2); 3]));
        assert_eq!(
            frame_negative(&roll, &roll.frames[0], &params, &pixel()).end_points,
            EndPoints::Rgb([DensityRange::new(0.05, 1.2); 3])
        );
        roll.frames[0].overrides.film_base = Some(base);
        assert_eq!(
            frame_negative(&roll, &roll.frames[0], &params, &pixel()).end_points,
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

        let shifted = frame_negative(&roll, &roll.frames[0], &params, &pixel()).end_points;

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
        let reference = reference_exposure(frames.iter().map(|frame| frame.exposure));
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
        assert_eq!(reference_exposure([None].into_iter()), None);
    }
}
