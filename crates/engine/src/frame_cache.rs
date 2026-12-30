//! The conversion input of the frame on screen. A change of a conversion
//! setting (exposure, white balance, curve, end points, film base) then
//! runs only the conversion again, without the decode and the steps before.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use inverso_core::{DefectSettings, LinearImage, Matrix3, NegativeParams, NormRect, downscale};
use inverso_detect::FrameGeometry;
use inverso_gpu::GpuImage;
use inverso_project::{FilmFormat, FilmType, Frame, ManualDust, Roll};

use crate::backend::GpuNotice;
use crate::dust::DustSpots;
use crate::error::FrameError;
use crate::params::{FringeCorrection, effective_params, fringe_correction};
use crate::pipeline::{RenderSize, Rendered};

/// Largest long side of the image that gives the density histogram. The
/// same as the preview of the frame view, so a preview uses all its pixels,
/// and a full-size frame needs no full-size density image.
const HISTOGRAM_LONG_SIDE: usize = 1600;

/// The id of the next conversion input.
static NEXT_INPUT_ID: AtomicU64 = AtomicU64::new(0);

/// Every setting that changes the conversion input of a frame (see
/// [`ConversionInput`]), besides the scan file contents. The other
/// settings change only the conversion and the steps after it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct InputKey {
    source: PathBuf,
    flat_field: Option<PathBuf>,
    crop: Option<(NormRect, f32)>,
    fringes: Option<FringeCorrection>,
    size: RenderSize,
    /// The film sets the slide gain and the defect detection.
    film: FilmType,
    /// The format sets the film axis of the defect detection.
    format: FilmFormat,
    /// The image area sets the pixel scale of the defect detection, also if
    /// the user set the crop.
    geometry: Option<FrameGeometry>,
    defects: Option<DefectSettings>,
    manual_dust: ManualDust,
    /// Sets the exposure gain of the scan.
    reference_exposure: Option<f32>,
}

impl InputKey {
    /// The key of `frame` of `roll` at `size`, with the roll analysis
    /// `params`.
    pub fn of(roll: &Roll, frame: &Frame, params: &NegativeParams, size: RenderSize) -> Self {
        Self {
            source: frame.source.clone(),
            flat_field: roll.flat_field.clone(),
            crop: effective_params(roll, frame).crop,
            fringes: fringe_correction(roll),
            size,
            film: roll.film,
            format: roll.format,
            geometry: frame.geometry.clone(),
            defects: frame.overrides.defects,
            manual_dust: frame.overrides.manual_dust.clone(),
            reference_exposure: params.reference_exposure,
        }
    }
}

/// The linear frame just before the conversion: after the flat field, the
/// crop, the fringe removal, the downscale, the dust fill, and the slide
/// exposure gain.
#[derive(Debug)]
pub(crate) struct ConversionInput {
    /// The image at its rendered size. It stays on the CPU also on the GPU
    /// backend: it gives the CPU fallback and the gray world of a slide. An
    /// uncropped photo at full size shares its pixels with the decoded photo.
    pub image: Arc<LinearImage>,
    /// Size of the same view at full resolution.
    pub full_width: usize,
    pub full_height: usize,
    pub dust: Option<DustSpots>,
    /// Why the GPU failed, if the CPU made the crop.
    pub gpu_notice: Option<GpuNotice>,
    /// Exposure gain of the scan; see [`crate::exposure_gain`].
    pub gain: f32,
    pub camera_to_xyz: Matrix3,
    /// A copy of the image in GPU memory, so a conversion needs no upload.
    /// `None` on the CPU backend or if the upload failed.
    pub gpu: Option<GpuImage>,
    /// The downscaled image of the histogram, made at the first use.
    histogram_proxy: OnceLock<LinearImage>,
    /// Different for each input made in this process, so a viewer can tell
    /// a new input from the one it has (a freed input can leave a new one
    /// at the same address).
    pub id: u64,
}

impl ConversionInput {
    /// The input of a frame of a roll.
    pub fn new(frame: Rendered, gain: f32, camera_to_xyz: Matrix3) -> Self {
        let Rendered {
            image,
            full_width,
            full_height,
            dust,
            gpu_notice,
        } = frame;
        Self {
            dust,
            gpu_notice,
            gain,
            ..Self::of_photo(Arc::new(image), (full_width, full_height), camera_to_xyz)
        }
    }

    /// The input of a digital photo. The exposure of a photo is in its matrix,
    /// so the input has no gain.
    pub fn of_photo(
        image: Arc<LinearImage>,
        (full_width, full_height): (usize, usize),
        camera_to_xyz: Matrix3,
    ) -> Self {
        Self {
            image,
            full_width,
            full_height,
            dust: None,
            gpu_notice: None,
            gain: 1.0,
            camera_to_xyz,
            gpu: None,
            histogram_proxy: OnceLock::new(),
            id: NEXT_INPUT_ID.fetch_add(1, Ordering::Relaxed),
        }
    }

    /// The image that gives the density histogram: the image itself, or a
    /// copy with a long side of [`HISTOGRAM_LONG_SIDE`] if it is larger.
    pub fn histogram_image(&self) -> &LinearImage {
        let image = &self.image;
        if image.width().max(image.height()) <= HISTOGRAM_LONG_SIDE {
            return image;
        }
        self.histogram_proxy
            .get_or_init(|| downscale(image, HISTOGRAM_LONG_SIDE))
    }
}

/// The conversion inputs of the last renders of one frame: at most one per
/// render size (the preview and the full size). A full-size entry takes
/// about 300 MB for 26 MP, so the entries of other frames are freed.
#[derive(Debug, Default)]
pub(crate) struct FrameCache {
    entries: Mutex<Vec<(InputKey, Arc<ConversionInput>)>>,
}

impl FrameCache {
    /// The input of `key`: from the cache, else from `make`, which then
    /// replaces the entry of the same size.
    pub fn get_or_insert(
        &self,
        key: InputKey,
        make: impl FnOnce() -> Result<ConversionInput, FrameError>,
    ) -> Result<Arc<ConversionInput>, FrameError> {
        if let Some((_, input)) = self.lock().iter().find(|(cached, _)| *cached == key) {
            return Ok(Arc::clone(input));
        }
        // Free the old entry before the new one takes memory.
        self.lock().retain(|(cached, _)| keeps(cached, &key));
        let input = Arc::new(make()?);
        let mut entries = self.lock();
        // Another render can have made an entry of the same size meanwhile.
        entries.retain(|(cached, _)| keeps(cached, &key));
        entries.push((key, Arc::clone(&input)));
        Ok(input)
    }

    fn lock(&self) -> MutexGuard<'_, Vec<(InputKey, Arc<ConversionInput>)>> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Returns `true` if the entry of `cached` can stay next to that of `new`:
/// the same frame at the other size.
fn keeps(cached: &InputKey, new: &InputKey) -> bool {
    cached.source == new.source && cached.size != new.size
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use inverso_core::color::srgb_encode;
    use inverso_core::test_utils::speckled_negative;
    use inverso_core::{
        ColorShift, DensityRange, EndPoints, FilmBase, LinearImage, NegativeParams,
    };
    use inverso_io::ExportOptions;
    use inverso_project::{DustSpot, FilmFormat, FilmType, Frame, FringeRemoval, Roll};

    use crate::{Engine, RenderSize, decode_log};

    const SCAN: (usize, usize) = (600, 400);
    const PREVIEW: RenderSize = RenderSize::LongSide(300);

    fn base() -> FilmBase {
        FilmBase::try_new([0.8, 0.5, 0.3]).unwrap()
    }

    /// A roll of one grainy scan with a speck, written as an sRGB TIFF in
    /// a folder of its own, with a dust spot of the user on the speck so
    /// each render fills it. The conversion values are set, so it needs
    /// no analysis.
    fn roll(name: &str) -> Roll {
        let dir = std::env::temp_dir().join(format!("inverso-engine-frame-cache-{name}"));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let source = dir.join("scan.tif");
        write_scan(&source);
        let mut roll = Roll::new(FilmType::C41, FilmFormat::Mm35, vec![Frame::new(1, source)]);
        roll.negative = Some(NegativeParams {
            film_base: base(),
            end_points: EndPoints::Rgb([DensityRange::new(0.2, 1.4); 3]),
            reference_exposure: None,
        });
        roll.frames[0].overrides.manual_dust.added.push(DustSpot {
            x: 0.25,
            y: 0.25,
            radius: 0.01,
        });
        roll
    }

    fn write_scan(path: &Path) {
        let (width, height) = SCAN;
        let negative = speckled_negative(width, height, &base(), &[(150.5, 100.5)], 2.0, 1.0);
        let data = negative.rows().flatten().map(|&v| srgb_encode(v)).collect();
        let encoded = LinearImage::try_new(width, height, data).unwrap();
        inverso_io::export(&encoded, &ExportOptions::default(), None, path, &[]).unwrap();
    }

    /// Renders the frame with the cache of `engine` and gives the image
    /// and the number of decodes of the render.
    fn cached_render(engine: &Engine, roll: &Roll, size: RenderSize) -> (LinearImage, usize) {
        let source = &roll.frames[0].source;
        let before = decode_log::count(source);
        let (rendered, _) = engine.render_with_histogram(roll, 0, size, |_| {}).unwrap();
        (rendered.image, decode_log::count(source) - before)
    }

    #[test]
    fn a_conversion_setting_reuses_the_input_and_gives_the_same_image() {
        let mut roll = roll("conversion");
        let engine = Engine::default();
        assert_eq!(cached_render(&engine, &roll, PREVIEW).1, 1);

        roll.frames[0].overrides.exposure = Some(0.5);
        roll.frames[0].overrides.temperature = Some(-10.0);
        roll.frames[0].overrides.mirror = true;
        let (image, decodes) = cached_render(&engine, &roll, PREVIEW);

        assert_eq!(decodes, 0, "the scan is not decoded again");
        let (fresh, histogram) = Engine::default()
            .render_with_histogram(&roll, 0, PREVIEW, |_| {})
            .unwrap();
        assert_eq!(image, fresh.image, "the same image as without the cache");
        let (_, cached_histogram) = engine
            .render_with_histogram(&roll, 0, PREVIEW, |_| {})
            .unwrap();
        assert_eq!(cached_histogram, histogram);
    }

    #[test]
    fn the_crop_the_dust_and_the_size_change_the_input() {
        let mut roll = roll("input");
        let engine = Engine::default();
        cached_render(&engine, &roll, PREVIEW);

        roll.frames[0].overrides.crop = Some(inverso_core::NormRect {
            x: 0.1,
            y: 0.1,
            width: 0.8,
            height: 0.8,
        });
        assert_eq!(cached_render(&engine, &roll, PREVIEW).1, 1, "crop");

        roll.frames[0].overrides.manual_dust.added.clear();
        assert_eq!(cached_render(&engine, &roll, PREVIEW).1, 1, "dust");

        assert_eq!(cached_render(&engine, &roll, RenderSize::Full).1, 1, "size");
        assert_eq!(
            cached_render(&engine, &roll, PREVIEW).1,
            0,
            "the entry of the other size stays"
        );
    }

    #[test]
    fn each_fringe_amount_changes_the_input() {
        let mut roll = roll("fringes");
        let engine = Engine::default();
        cached_render(&engine, &roll, PREVIEW);

        let mut setting = FringeRemoval::new(ColorShift {
            red: 0.001,
            blue: -0.001,
        });
        roll.fringe_removal = Some(setting);
        assert_eq!(cached_render(&engine, &roll, PREVIEW).1, 1, "turned on");

        setting.shift_amount = 0.5;
        roll.fringe_removal = Some(setting);
        assert_eq!(cached_render(&engine, &roll, PREVIEW).1, 1, "shift amount");

        setting.fringe_amount = 0.5;
        roll.fringe_removal = Some(setting);
        assert_eq!(cached_render(&engine, &roll, PREVIEW).1, 1, "fringe amount");

        assert_eq!(cached_render(&engine, &roll, PREVIEW).1, 0, "no change");
    }

    #[test]
    fn renders_without_the_cache_decode_each_time() {
        let roll = roll("uncached");
        let engine = Engine::default();
        for decodes in 1..=2 {
            engine.render(&roll, 0, PREVIEW, |_| {}).unwrap();
            assert_eq!(decode_log::count(&roll.frames[0].source), decodes);
        }
    }
}
