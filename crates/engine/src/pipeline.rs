//! The steps from a scan file to the final image of one frame.

use std::cell::Cell;
use std::path::Path;
use std::sync::Arc;

use inverso_core::{
    BwSource, ColorShift, CropGeometry, DEFAULT_BASE_PERCENTILE, DefectSettings, DensityError,
    DensityHistogram, EndPointPercentiles, EndPoints, FilmBase, FlatField, LinearImage,
    MIN_SLIDE_VALUE, Matrix3, NegativeParams, NormRect, OutputColorSpace, OutputTransform,
    SLIDE_BLACK_PERCENTILE, ToneLut, crop_with_geometry, density, downscale, frame_sample_in_rect,
    frame_sample_percentile, gray_world, levels, log_values, normalize, orient, remove_fringes,
    slide_end_points,
};
use inverso_gpu::{Conversion, FrameImage, FrameJob, GpuError, GpuImage, Inversion};
use inverso_project::{BwOutput, FilmType, Frame, Roll};
use inverso_retouch::{
    DefectMap, DetectInput, DustMask, FilmAxis, PixelScale, detect_defects, detect_defects_with,
    write_debug_images,
};

use crate::backend::{Backend, GpuNotice};
use crate::defects::{DefectCache, DefectKey, film_axis, film_scale};
use crate::dust::{DustSpots, needs_dust_fill, remove_dust};
use crate::engine::{Progress, Step};
use crate::error::{EngineError, FrameError};
use crate::frame_cache::{ConversionInput, FrameCache, InputKey};
use crate::params::{
    FULL_SCAN, effective_params, frame_curve, frame_end_points, fringe_correction,
};
use crate::thumbnail_cache::InputCache;
use crate::view::FrameView;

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
    /// Why the GPU failed, if the CPU made a step of this image instead.
    pub gpu_notice: Option<GpuNotice>,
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
            gpu_notice: None,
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
            gpu_notice: self.gpu_notice,
        }
    }
}

/// Color space of the previews and the thumbnails: screens show sRGB.
pub(crate) const PREVIEW_SPACE: OutputColorSpace = OutputColorSpace::Srgb;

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
    /// Camera that scanned the frame, from the file metadata.
    pub scanning_device: Option<String>,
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
    let scanning_device = decoded.source_info.scanning_device();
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
        scanning_device,
    })
}

/// The pixel geometry of the crop of `frame` in a scan of `scan_size`
/// pixels, with the color shift to correct. Returns `None` if there is
/// nothing to do: the frame has no crop and the roll has no active shift.
fn crop_geometry(roll: &Roll, frame: &Frame, scan_size: (usize, usize)) -> Option<CropGeometry> {
    let (width, height) = scan_size;
    let shift = fringe_correction(roll).unwrap_or_default().shift;
    let full_scan = (shift != ColorShift::default()).then_some((FULL_SCAN, 0.0));
    let (rect, angle_deg) = effective_params(roll, frame).crop.or(full_scan)?;
    Some(CropGeometry::new(width, height, rect, angle_deg).with_color_shift(shift))
}

/// Cuts the crop of `frame` (see [`crop_geometry`]) from `image`, a full scan
/// at any scale. The crop keeps its shape: only the user turns a frame.
pub(crate) fn crop_frame(roll: &Roll, frame: &Frame, image: LinearImage) -> LinearImage {
    match crop_geometry(roll, frame, (image.width(), image.height())) {
        Some(crop) => crop_with_geometry(&image, &crop),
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

    /// The transform from the tone curve output to `space`. A B&W image
    /// has equal channels and needs no camera matrix.
    pub fn output_transform(
        self,
        camera_to_xyz: Matrix3,
        space: OutputColorSpace,
    ) -> OutputTransform {
        match self {
            Self::Gray(_) => OutputTransform::gray(space),
            Self::Color | Self::Slide => OutputTransform::new(camera_to_xyz, space),
        }
    }

    /// The first step of the GPU conversion: the density with `film_base`
    /// for a negative, the levels after `slide_gain` for a slide.
    fn inversion(self, film_base: FilmBase, camera_to_xyz: Matrix3, slide_gain: f32) -> Inversion {
        match self {
            Self::Color => Inversion::Color { film_base },
            Self::Gray(source) => Inversion::Gray {
                film_base,
                weights: source.weights(camera_to_xyz),
            },
            Self::Slide => Inversion::Slide { gain: slide_gain },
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

/// Returns `true` if the conversion values of `frame` depend on its pixels:
/// a slide with gray world.
pub(crate) fn needs_frame_image(roll: &Roll, frame: &Frame) -> bool {
    Process::of(roll) == Process::Slide && effective_params(roll, frame).gray_world
}

/// Conversion values of `frame`: the manual film base (black point) of the
/// frame, else the automatic one of `params`, and the end points of
/// [`frame_end_points`] moved by the corrections of the frame. A slide
/// frame with gray world gets the white points that make the midtones of
/// `image` neutral, before the corrections, so the fine white balance
/// still works on top of it. `image` is the frame at its rendered size; it
/// can be `None` only if [`needs_frame_image`] is `false`.
pub(crate) fn frame_negative(
    roll: &Roll,
    frame: &Frame,
    params: &NegativeParams,
    image: Option<&LinearImage>,
) -> NegativeParams {
    debug_assert!(
        image.is_some() || !needs_frame_image(roll, frame),
        "the gray world of frame {} needs its image",
        frame.number
    );
    let effective = effective_params(roll, frame);
    let end_points = frame_end_points(roll, frame, params);
    let end_points = match (Process::of(roll), image) {
        (Process::Slide, Some(image)) if effective.gray_world => effective
            .corrections
            .shift_slide_points(&gray_world(image, &end_points)),
        (Process::Slide, _) => effective.corrections.shift_slide_points(&end_points),
        (Process::Color | Process::Gray(_), _) => {
            effective.corrections.shift_end_points(&end_points)
        }
    };
    NegativeParams {
        film_base: effective.film_base.unwrap_or(params.film_base),
        end_points,
        ..*params
    }
}

/// Converts a flat-fielded, cropped, and resized scan to the final image:
/// encoded output values of `space` in 0.0–1.0. A B&W conversion uses only
/// the gray value, and the image has three equal channels.
pub(crate) fn convert(
    params: &NegativeParams,
    curve: &ToneLut,
    image: &LinearImage,
    camera_to_xyz: Matrix3,
    process: Process,
    space: OutputColorSpace,
) -> LinearImage {
    let normalized = match process {
        Process::Slide => levels(image, &params.end_points),
        Process::Color | Process::Gray(_) => {
            let density = process.end_point_values(image, &params.film_base, camera_to_xyz);
            normalize(&density, &params.end_points)
        }
    };
    process
        .output_transform(camera_to_xyz, space)
        .render(&normalized, curve)
}

/// The decoded scan of a frame, before the flat field.
struct Scan {
    image: LinearImage,
    /// Exposure gain of the scan; see [`exposure_gain`].
    gain: f32,
    camera_to_xyz: Matrix3,
}

impl Scan {
    fn size(&self) -> (usize, usize) {
        (self.image.width(), self.image.height())
    }
}

/// The full-resolution crop of a scan after the flat field.
struct CroppedScan {
    image: LinearImage,
    /// Pixel size of the full scan.
    scan_size: (usize, usize),
    /// Exposure gain of the scan; see [`exposure_gain`].
    gain: f32,
    camera_to_xyz: Matrix3,
    /// Why the GPU failed, if the CPU made the crop.
    gpu_notice: Option<GpuNotice>,
}

/// Everything that the conversion of a frame needs from an analyzed roll.
pub(crate) struct Pipeline<'a> {
    roll: &'a Roll,
    params: NegativeParams,
    flat: Option<Arc<FlatField>>,
    defects: &'a DefectCache,
    backend: &'a Backend,
    /// Color space of the converted images.
    space: OutputColorSpace,
}

/// The input of the defect detection of one frame (see
/// [`Pipeline::defect_scan`]).
#[derive(Clone, Debug)]
pub struct DefectScan {
    pub image: LinearImage,
    pub film_base: FilmBase,
    pub film_axis: FilmAxis,
    /// The scale of the detector parameters for this scan.
    pub scale: PixelScale,
}

impl DefectScan {
    /// The detector input for the whole crop of this scan.
    pub fn detect_input<'a>(
        &'a self,
        film_type: FilmType,
        settings: &'a DefectSettings,
    ) -> DetectInput<'a> {
        DetectInput {
            image: &self.image,
            film_base: &self.film_base,
            film_type,
            film_axis: self.film_axis,
            scale: self.scale,
            settings,
        }
    }
}

impl<'a> Pipeline<'a> {
    /// Prepares the conversion with the flat field of the roll, the cache
    /// of the detected defects, and the `backend` of the pixel steps. An
    /// analysis of another film type (color for a B&W roll, or the reverse)
    /// counts as no analysis.
    pub fn new(
        roll: &'a Roll,
        flat: Option<Arc<FlatField>>,
        defects: &'a DefectCache,
        backend: &'a Backend,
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
            backend,
            space: PREVIEW_SPACE,
        })
    }

    /// Converts to `space` in place of the preview space.
    pub fn with_output_space(mut self, space: OutputColorSpace) -> Self {
        self.space = space;
        self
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
    ///
    /// With `cache`, the conversion input of the frame (see
    /// [`ConversionInput`]) comes from the cache if its settings did not
    /// change, so only the conversion runs. On the GPU backend the cached
    /// input also stays in GPU memory.
    ///
    /// Without `cache`, on the GPU backend, a render at a long side (a
    /// thumbnail) runs on the CPU, and a full-size frame with no CPU step
    /// between the crop and the conversion goes through the GPU in one
    /// chain. Else the GPU makes the crop, the CPU steps run on it, and the
    /// GPU converts the result.
    pub fn develop(
        &self,
        frame: &Frame,
        size: RenderSize,
        histogram: Option<&mut DensityHistogram>,
        progress: &dyn Fn(Progress),
        cache: Option<&FrameCache>,
    ) -> Result<Rendered, FrameError> {
        let input = match cache {
            Some(cache) => self.cached_input(frame, size, progress, cache, true)?,
            None if self.backend.gpu().is_some() && size != RenderSize::Full => {
                // A small render without a cached input would send the
                // full-resolution crop over the bus only to downscale it:
                // the CPU is faster.
                return self
                    .on_cpu()
                    .develop(frame, size, histogram, progress, None);
            }
            None => {
                let scan = self.decoded_scan(frame)?;
                if self.backend.gpu().is_some()
                    && self.needs_no_cpu_step(frame, size, histogram.is_some())
                {
                    return self.develop_in_one_chain(frame, scan);
                }
                Arc::new(self.conversion_input(frame, scan, size, progress)?)
            }
        };
        Ok(self.convert_input(frame, &input, histogram))
    }

    /// The thumbnail of the frame at `index`, with its conversion input from
    /// `cache` if its settings did not change. It is made on the CPU, because
    /// the GPU is slower for a small render; see [`Self::develop`].
    pub fn thumbnail(
        &self,
        index: usize,
        long_side: usize,
        cache: &InputCache<InputKey>,
    ) -> Result<LinearImage, EngineError> {
        let frame = self.frame(index)?;
        let size = RenderSize::LongSide(long_side);
        let key = InputKey::of(self.roll, frame, &self.params, size);
        let cpu = self.on_cpu();
        let input = match cache.get(index, &key) {
            Some(input) => input,
            None => {
                let scan = cpu.decoded_scan(frame)?;
                let input = Arc::new(cpu.conversion_input(frame, scan, size, &|_| {})?);
                cache.insert(index, key, Arc::clone(&input));
                input
            }
        };
        Ok(cpu.convert_input(frame, &input, None).image)
    }

    /// The same conversion on the CPU backend.
    fn on_cpu(&self) -> Pipeline<'a> {
        static CPU: Backend = Backend::Cpu;
        Pipeline {
            flat: self.flat.clone(),
            backend: &CPU,
            ..*self
        }
    }

    /// The steps of `scan` of `frame` before the conversion, on the
    /// backend: the flat field, the crop with the color shift, the defect
    /// detection, the fringe rule, the downscale to `size`, the dust fill,
    /// and the exposure gain of a slide.
    fn conversion_input(
        &self,
        frame: &Frame,
        scan: Scan,
        size: RenderSize,
        progress: &dyn Fn(Progress),
    ) -> Result<ConversionInput, FrameError> {
        let CroppedScan {
            image,
            scan_size,
            gain,
            camera_to_xyz,
            gpu_notice,
        } = self.crop_scan(frame, scan)?;
        let (detected, defect_notice) =
            self.detected_defects(frame, &image, scan_size, gain, progress);
        // The width of a fringe is in scan pixels, so the rule needs the full
        // resolution. It comes after the detection, so a change of its
        // strength keeps the detected defects.
        let image = remove_fringes(image, self.fringe_strength());
        let rendered = Rendered::new(image, size);
        // Dust is repaired on the linear data at the rendered size: on the
        // proxy for a preview, at full resolution for the export.
        let mut rendered = remove_dust(self.roll, frame, scan_size, detected.as_deref(), rendered);
        // A slide has no film base to scale, so the image gets the gain.
        if Process::of(self.roll) == Process::Slide && gain != 1.0 {
            rendered.image = rendered.image.scaled(gain);
        }
        rendered.gpu_notice = gpu_notice.or(defect_notice);
        Ok(ConversionInput::new(rendered, gain, camera_to_xyz))
    }

    /// A copy of `image` in GPU memory on the GPU backend, or `None`. If the
    /// upload fails, each conversion uploads the image again.
    fn upload(&self, image: &LinearImage) -> Option<GpuImage> {
        let gpu = self.backend.gpu()?;
        gpu.upload(image)
            .inspect_err(|error| tracing::warn!("the frame stays on the CPU: {error}"))
            .ok()
    }

    /// Converts `input` of `frame` on the backend; see [`convert`]. With
    /// `histogram`, the values of the input in the space of the end points
    /// are also added to it, from [`ConversionInput::histogram_image`].
    fn convert_input(
        &self,
        frame: &Frame,
        input: &ConversionInput,
        histogram: Option<&mut DensityHistogram>,
    ) -> Rendered {
        let process = Process::of(self.roll);
        let (params, conversion) = self.conversion(frame, input, histogram);
        let (image, convert_notice) = self.backend.run(
            &input.frame.image,
            |gpu, image| {
                gpu.run(&FrameJob {
                    image: input
                        .gpu
                        .as_ref()
                        .map_or(FrameImage::Cpu(image), FrameImage::Gpu),
                    flat_field: None,
                    crop: None,
                    conversion: Some(&conversion),
                })
            },
            |image| {
                convert(
                    &params,
                    &conversion.curve,
                    image,
                    input.camera_to_xyz,
                    process,
                    self.space,
                )
            },
        );
        let rendered = Rendered {
            image,
            full_width: input.frame.full_width,
            full_height: input.frame.full_height,
            dust: self.oriented_dust(frame, input),
            gpu_notice: input.frame.gpu_notice.clone().or(convert_notice),
        };
        rendered.oriented(self.roll, frame)
    }

    /// The frame on screen for a viewer that converts on its own GPU
    /// device: the cached conversion input of `frame` at `size`, its
    /// conversion, and a small converted copy made on the CPU. With
    /// `histogram`, the values of the input in the space of the end points
    /// are also added to it, as in [`Self::develop`].
    pub fn view(
        &self,
        frame: &Frame,
        size: RenderSize,
        histogram: Option<&mut DensityHistogram>,
        progress: &dyn Fn(Progress),
        cache: &FrameCache,
    ) -> Result<FrameView, FrameError> {
        // The viewer converts on its own device: no copy on the engine device.
        let input = self.cached_input(frame, size, progress, cache, false)?;
        let (params, conversion) = self.conversion(frame, &input, histogram);
        let preview = convert(
            &params,
            &conversion.curve,
            input.histogram_image(),
            input.camera_to_xyz,
            Process::of(self.roll),
            self.space,
        );
        let effective = effective_params(self.roll, frame);
        Ok(FrameView::new(
            Arc::clone(&input),
            conversion,
            preview,
            (effective.mirror, effective.orientation.quarter_turns()),
            self.oriented_dust(frame, &input),
        ))
    }

    /// The conversion input of `frame` at `size` from `cache`, or made and
    /// kept there. With `upload`, a new input also gets a copy in the
    /// memory of the GPU backend.
    fn cached_input(
        &self,
        frame: &Frame,
        size: RenderSize,
        progress: &dyn Fn(Progress),
        cache: &FrameCache,
        upload: bool,
    ) -> Result<Arc<ConversionInput>, FrameError> {
        let key = InputKey::of(self.roll, frame, &self.params, size);
        cache.get_or_insert(key, || {
            let scan = self.decoded_scan(frame)?;
            let mut input = self.conversion_input(frame, scan, size, progress)?;
            if upload {
                input.gpu = self.upload(&input.frame.image);
            }
            Ok(input)
        })
    }

    /// The conversion of `input` of `frame` and the values that give it.
    /// With `histogram`, the values of the input in the space of the end
    /// points are also added to it, from [`ConversionInput::histogram_image`].
    fn conversion(
        &self,
        frame: &Frame,
        input: &ConversionInput,
        histogram: Option<&mut DensityHistogram>,
    ) -> (NegativeParams, Conversion) {
        let process = Process::of(self.roll);
        let camera_to_xyz = input.camera_to_xyz;
        let params = self.frame_params(frame, input.gain, Some(&input.frame.image));
        if let Some(histogram) = histogram {
            let image = input.histogram_image();
            histogram.add(&process.end_point_values(image, &params.film_base, camera_to_xyz));
        }
        let conversion = Conversion {
            inversion: process.inversion(params.film_base, camera_to_xyz, 1.0),
            end_points: params.end_points,
            transform: process.output_transform(camera_to_xyz, self.space),
            curve: frame_curve(self.roll, frame).lut(),
        };
        (params, conversion)
    }

    /// The dust spots of `input` in the current orientation of `frame`: a
    /// cached input keeps the spots of the orientation it was made with.
    fn oriented_dust(&self, frame: &Frame, input: &ConversionInput) -> Option<DustSpots> {
        let effective = effective_params(self.roll, frame);
        input.frame.dust.clone().map(|dust| {
            dust.with_orientation(effective.mirror, effective.orientation.quarter_turns())
        })
    }

    /// Returns `true` if nothing between the crop and the conversion of
    /// `frame` needs the CPU: a full-size render without a histogram, the
    /// fringe rule, dust to fill, or the gray world of a slide.
    fn needs_no_cpu_step(&self, frame: &Frame, size: RenderSize, histogram: bool) -> bool {
        size == RenderSize::Full
            && !histogram
            && self.fringe_strength() == 0.0
            && !needs_dust_fill(frame)
            && !needs_frame_image(self.roll, frame)
    }

    /// Strength of the fringe rule on the frames of the roll, 0.0 = off.
    fn fringe_strength(&self) -> f32 {
        fringe_correction(self.roll).unwrap_or_default().strength
    }

    /// Converts `scan` of `frame` at full size in one GPU chain, from the
    /// flat field to the output color; see [`Self::needs_no_cpu_step`]. If
    /// the GPU fails, the CPU does the same steps.
    fn develop_in_one_chain(&self, frame: &Frame, scan: Scan) -> Result<Rendered, FrameError> {
        let scan_size = scan.size();
        let flat_field = self.flat_map(scan_size)?;
        let crop = crop_geometry(self.roll, frame, scan_size);
        let process = Process::of(self.roll);
        let Scan {
            image,
            gain,
            camera_to_xyz,
        } = scan;
        let slide_gain = if process == Process::Slide { gain } else { 1.0 };
        let params = self.frame_params(frame, gain, None);
        let conversion = Conversion {
            inversion: process.inversion(params.film_base, camera_to_xyz, slide_gain),
            end_points: params.end_points,
            transform: process.output_transform(camera_to_xyz, self.space),
            curve: frame_curve(self.roll, frame).lut(),
        };
        let (image, gpu_notice) = self.backend.run(
            image,
            |gpu, image| {
                let job = FrameJob {
                    image: FrameImage::Cpu(image),
                    flat_field,
                    crop,
                    conversion: Some(&conversion),
                };
                gpu.run(&job).map(Ok)
            },
            |image| -> Result<LinearImage, FrameError> {
                let mut image = self.flat_and_crop_on_cpu(frame, image)?;
                if slide_gain != 1.0 {
                    image = image.scaled(slide_gain);
                }
                Ok(convert(
                    &params,
                    &conversion.curve,
                    &image,
                    camera_to_xyz,
                    process,
                    self.space,
                ))
            },
        );
        let rendered = Rendered::new(image?, RenderSize::Full);
        // There is no dust to fill, so this gives only the spots for a viewer.
        let mut rendered = remove_dust(self.roll, frame, scan_size, None, rendered);
        rendered.gpu_notice = gpu_notice;
        Ok(rendered.oriented(self.roll, frame))
    }

    /// The conversion values of `frame` for a scan with the exposure
    /// `gain`; see [`frame_negative`]. The film base of a negative gets
    /// 1 / `gain` the light, which is the same as the image with `gain`
    /// times the light, without a copy of the image.
    fn frame_params(
        &self,
        frame: &Frame,
        gain: f32,
        image: Option<&LinearImage>,
    ) -> NegativeParams {
        let frame_params = frame_negative(self.roll, frame, &self.params, image);
        match Process::of(self.roll) {
            Process::Slide => frame_params,
            Process::Color | Process::Gray(_) => NegativeParams {
                film_base: frame_params.film_base.scaled(1.0 / gain),
                ..frame_params
            },
        }
    }

    /// Decodes the scan of `frame`.
    fn decoded_scan(&self, frame: &Frame) -> Result<Scan, FrameError> {
        #[cfg(test)]
        crate::decode_log::record(&frame.source);
        let decoded = inverso_io::decode(&frame.source)?;
        Ok(Scan {
            gain: exposure_gain(self.params.reference_exposure, decoded.source_info.exposure),
            image: decoded.camera_image.image,
            camera_to_xyz: decoded.camera_image.camera_to_xyz,
        })
    }

    /// The flat-field map of the roll for a scan of `scan_size` pixels, or
    /// `None` if the roll has no flat field.
    fn flat_map(&self, scan_size: (usize, usize)) -> Result<Option<&LinearImage>, FrameError> {
        let (width, height) = scan_size;
        let map = self.flat.as_deref().map(|flat| flat.map_for(width, height));
        Ok(map.transpose()?)
    }

    /// Applies the flat field to `scan` of `frame` and cuts the crop at
    /// full resolution, on the backend.
    fn crop_scan(&self, frame: &Frame, scan: Scan) -> Result<CroppedScan, FrameError> {
        let scan_size = scan.size();
        let flat_field = self.flat_map(scan_size)?;
        let crop = crop_geometry(self.roll, frame, scan_size);
        let (image, gpu_notice) = self.backend.run(
            scan.image,
            |gpu, image| {
                let job = FrameJob {
                    image: FrameImage::Cpu(image),
                    flat_field,
                    crop,
                    conversion: None,
                };
                gpu.run(&job).map(Ok)
            },
            |image| self.flat_and_crop_on_cpu(frame, image),
        );
        Ok(CroppedScan {
            image: image?,
            scan_size,
            gain: scan.gain,
            camera_to_xyz: scan.camera_to_xyz,
            gpu_notice,
        })
    }

    /// The CPU version of the flat field and the crop of `image`, a scan of `frame`.
    fn flat_and_crop_on_cpu(
        &self,
        frame: &Frame,
        image: LinearImage,
    ) -> Result<LinearImage, FrameError> {
        let image = match &self.flat {
            Some(flat) => flat.apply(&image)?,
            None => image,
        };
        Ok(crop_frame(self.roll, frame, image))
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
    /// crop after the flat field, with the film base, the film axis, and
    /// the pixel scale.
    pub fn defect_scan(&self, frame: &Frame) -> Result<DefectScan, FrameError> {
        let scan = self.crop_scan(frame, self.decoded_scan(frame)?)?;
        let (film_base, film_axis) =
            self.defect_input(frame, &scan.image, scan.scan_size, scan.gain);
        let (scale, _) = film_scale(self.roll, frame, scan.scan_size);
        Ok(DefectScan {
            image: scan.image,
            film_base,
            film_axis,
            scale,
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
        write_debug_images(&scan.detect_input(self.roll.film, settings), folder).map_err(|source| {
            FrameError::DebugImages {
                path: folder.to_owned(),
                source,
            }
        })
    }

    /// The defects of `frame` at full resolution, or `None` if its
    /// detection is off. `image` is the full-resolution crop after the flat
    /// field, `gain` the exposure gain of the scan. The detection never
    /// runs on a preview, because the grain and the small specks need all
    /// pixels; the cache keeps its result for the next renders. `progress`
    /// tells when the render waits for a detection; see [`Self::develop`].
    /// On the GPU backend the filter steps run on the GPU; if it fails, the
    /// CPU detects and the notice says so.
    fn detected_defects(
        &self,
        frame: &Frame,
        image: &LinearImage,
        scan_size: (usize, usize),
        gain: f32,
        progress: &dyn Fn(Progress),
    ) -> (Option<Arc<DustMask>>, Option<GpuNotice>) {
        let Some(settings) = frame.overrides.defects else {
            return (None, None);
        };
        let (scale, scale_source) = film_scale(self.roll, frame, scan_size);
        let key = DefectKey::new(self.roll, frame, settings, scale);
        let notice = Cell::new(None);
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
                let (film_base, film_axis) = self.defect_input(frame, image, scan_size, gain);
                let input = DetectInput {
                    image,
                    film_base: &film_base,
                    film_type: self.roll.film,
                    film_axis,
                    scale,
                    settings: &settings,
                };
                let (map, gpu_notice) = self.backend.run(
                    (),
                    |gpu, ()| {
                        detect_defects_with(&input, gpu)
                            .map_err(|error| GpuError::Job(error.to_string()))
                    },
                    |()| detect_defects(&input),
                );
                notice.set(gpu_notice);
                tracing::info!(
                    frame = frame.number,
                    regions = map.regions.len(),
                    flags = ?map.flags,
                    scale = scale.factor(),
                    scale_source = ?scale_source,
                    "defects detected"
                );
                map.dust_mask()
            },
        );
        if missed.get() {
            progress(step(1));
        }
        (Some(mask), notice.into_inner())
    }

    /// Tells if the export writes one gray channel: a B&W roll with the
    /// grayscale output.
    pub fn gray_output(&self) -> bool {
        self.roll.film.is_gray() && self.roll.bw_output == BwOutput::Gray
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

        let rebased = frame_negative(&roll, &roll.frames[0], &params, None);
        let kept = frame_negative(&roll, &roll.frames[1], &params, None);

        assert_eq!(
            rebased.end_points,
            EndPoints::Rgb([DensityRange::new(0.0, 2.0); 3])
        );
        // The end points found with a manual base win over manual roll ones.
        roll.end_points = Some(manual);
        assert_eq!(
            frame_negative(&roll, &roll.frames[0], &params, None).end_points,
            rebased.end_points
        );
        roll.end_points = None;
        assert_eq!(kept.end_points, manual);
        roll.frames[0].overrides.film_base = None;
        assert_eq!(
            frame_negative(&roll, &roll.frames[0], &params, None).end_points,
            params.end_points
        );
        // The frame's own automatic end points replace the roll ones and
        // follow its film base too.
        roll.frames[0].auto_end_points = Some(EndPoints::Rgb([DensityRange::new(0.05, 1.2); 3]));
        assert_eq!(
            frame_negative(&roll, &roll.frames[0], &params, None).end_points,
            EndPoints::Rgb([DensityRange::new(0.05, 1.2); 3])
        );
        roll.frames[0].overrides.film_base = Some(base);
        assert_eq!(
            frame_negative(&roll, &roll.frames[0], &params, None).end_points,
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

        let shifted = frame_negative(&roll, &roll.frames[0], &params, None).end_points;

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
            scanning_device: None,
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
