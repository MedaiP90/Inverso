//! Automatic defect detection of a frame: the film axis and the pixel scale
//! that the detector needs, and the cache of the detected masks.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use inverso_core::{ColorShift, DefectSettings, NormRect};
use inverso_detect::{FrameGeometry, Side};
use inverso_project::{FilmFormat, FilmType, Frame, Roll};
use inverso_retouch::{DustMask, FilmAxis, PixelScale};

use crate::engine::frame_format;
use crate::params::{effective_params, fringe_correction};

/// Largest number of detected masks that the engine keeps. A detection
/// takes about 2 s at 24 MP, and a viewer goes back and forth between a few
/// frames. The masks are run-length data, so they are small.
const DEFECT_CACHE_SIZE: usize = 8;

/// Largest relative difference between the scales of the long and the short
/// side that still gives their mean. Real cameras differ from the nominal
/// sizes by a few percent.
const SCALE_TOLERANCE: f32 = 0.05;

/// Largest relative difference between the aspect ratio of a crop and that
/// of the format. Any other crop shows a detail, not the whole frame.
const CROP_ASPECT_TOLERANCE: f32 = 0.04;

/// Direction of the film length in the cropped frame, before the turn and
/// the mirror of the frame. `frame_size` is the pixel size of the crop and
/// `scan_size` that of the full scan.
///
/// The film runs along the long side of the frame for 35mm, 6x7 and 6x9,
/// and along the short side for 6x4.5. A 6x6 frame is square, so the long
/// side of the scan gives the direction: a camera scan of a strip holds
/// more of the strip along its length.
pub fn film_axis(
    format: FilmFormat,
    frame_size: (usize, usize),
    scan_size: (usize, usize),
) -> FilmAxis {
    let along_long_side = |(width, height): (usize, usize)| {
        if width >= height {
            FilmAxis::Horizontal
        } else {
            FilmAxis::Vertical
        }
    };
    match format {
        FilmFormat::Mm35 | FilmFormat::Mm67 | FilmFormat::Mm69 => along_long_side(frame_size),
        FilmFormat::Mm645 => match along_long_side(frame_size) {
            FilmAxis::Horizontal => FilmAxis::Vertical,
            FilmAxis::Vertical => FilmAxis::Horizontal,
        },
        FilmFormat::Mm66 => along_long_side(scan_size),
    }
}

/// What gave the pixel scale of a frame, for the log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ScaleSource {
    /// The detected image area.
    Geometry,
    /// The crop of the frame.
    Crop,
    /// The pixel count of the scan: the size on the film is not known.
    ScanSize,
}

/// The pixel scale of `frame` on the film, from the first source that knows
/// it, in the order of [`ScaleSource`]. `scan_size` is the pixel size of the
/// full scan.
pub(crate) fn film_scale(
    roll: &Roll,
    frame: &Frame,
    scan_size: (usize, usize),
) -> (PixelScale, ScaleSource) {
    let (width, height) = scan_size;
    let scan = (width as f32, height as f32);
    let from_geometry = || {
        let px_per_mm = geometry_px_per_mm(frame.geometry.as_ref()?, roll.format, scan)?;
        Some((px_per_mm, ScaleSource::Geometry))
    };
    let from_crop = || {
        let (crop, _) = effective_params(roll, frame).crop?;
        Some((crop_px_per_mm(crop, roll, scan)?, ScaleSource::Crop))
    };
    match from_geometry().or_else(from_crop) {
        Some((px_per_mm, source)) => (PixelScale::from_px_per_mm(px_per_mm), source),
        None => (
            PixelScale::from_scan_size(width, height),
            ScaleSource::ScanSize,
        ),
    }
}

/// Pixels per mm from the measured sides of the detected image area, or
/// `None` if a fallback set both its width and its height.
fn geometry_px_per_mm(
    geometry: &FrameGeometry,
    format: FilmFormat,
    (scan_width, scan_height): (f32, f32),
) -> Option<f32> {
    let [top_left, top_right, bottom_right, bottom_left] = geometry.quad;
    let length = |from: [f32; 2], to: [f32; 2]| {
        ((to[0] - from[0]) * scan_width).hypot((to[1] - from[1]) * scan_height)
    };
    let width = (length(top_left, top_right) + length(bottom_left, bottom_right)) / 2.0;
    let height = (length(top_left, bottom_left) + length(top_right, bottom_right)) / 2.0;
    // A fallback moves a side to an expected position, so the distance to
    // the opposite side is not a measurement.
    let measured = |side: Side| {
        ![side, side.opposite()]
            .iter()
            .any(|side| geometry.fallback_sides.contains(side))
    };
    let ((long, long_measured), (short, short_measured)) = {
        let width = (width, measured(Side::Left));
        let height = (height, measured(Side::Top));
        if width.0 >= height.0 {
            (width, height)
        } else {
            (height, width)
        }
    };
    let (long_mm, short_mm) = frame_format(format).size_mm();
    let long_scale = (long_measured && long > 0.0).then_some(long / long_mm);
    let short_scale = (short_measured && short > 0.0).then_some(short / short_mm);
    match (long_scale, short_scale) {
        (Some(long), Some(short)) if (long / short - 1.0).abs() <= SCALE_TOLERANCE => {
            Some((long + short) / 2.0)
        }
        (Some(long), Some(short)) => {
            tracing::warn!(
                long_px_per_mm = long,
                short_px_per_mm = short,
                "the image area does not fit the film format; its long side gives the scale"
            );
            Some(long)
        }
        (long, short) => long.or(short),
    }
}

/// Pixels per mm from `crop`, or `None` if its aspect ratio is not that of
/// the format of `roll`. The crop is smaller than the image area by the
/// inner margin of the roll.
fn crop_px_per_mm(
    crop: NormRect,
    roll: &Roll,
    (scan_width, scan_height): (f32, f32),
) -> Option<f32> {
    let (width, height) = (crop.width * scan_width, crop.height * scan_height);
    let (long, short) = (width.max(height), width.min(height));
    let format = frame_format(roll.format);
    let aspect_error = (long / short / format.aspect_ratio() - 1.0).abs();
    let (long_mm, short_mm) = format.size_mm();
    let kept = 1.0 - 2.0 * roll.detect_params.inner_margin;
    (aspect_error <= CROP_ASPECT_TOLERANCE)
        .then_some((long / long_mm + short / short_mm) / 2.0 / kept)
}

/// Everything that changes the detection of one frame, besides the scan
/// file contents.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DefectKey {
    source: PathBuf,
    flat_field: Option<PathBuf>,
    crop: Option<(NormRect, f32)>,
    /// The detector sees the corrected shift. The strength of the fringe
    /// rule is not in the key, because the rule runs after the detection.
    color_shift: ColorShift,
    film: FilmType,
    format: FilmFormat,
    /// Factor of the pixel scale in thousandths: a smaller change does not
    /// matter to the detector.
    scale: u32,
    settings: DefectSettings,
}

impl DefectKey {
    /// The key of the detection of `frame` with `settings` at `scale`.
    pub fn new(roll: &Roll, frame: &Frame, settings: DefectSettings, scale: PixelScale) -> Self {
        Self {
            settings,
            source: frame.source.clone(),
            flat_field: roll.flat_field.clone(),
            crop: effective_params(roll, frame).crop,
            color_shift: fringe_correction(roll).unwrap_or_default().shift,
            film: roll.film,
            format: roll.format,
            scale: (scale.factor() * 1000.0).round() as u32,
        }
    }
}

/// The last detected masks at full resolution, the most recent first. The
/// result is never stored in the project file, so the first render of a
/// frame after a project opens detects again.
///
/// A detection takes about 2 s, so a render that needs a mask that another
/// render is detecting waits for it instead of detecting it again.
#[derive(Debug, Default)]
pub(crate) struct DefectCache {
    state: Mutex<CacheState>,
    /// Wakes the waiting renders when a detection ends.
    detected: Condvar,
}

#[derive(Debug, Default)]
struct CacheState {
    entries: VecDeque<(DefectKey, Arc<DustMask>)>,
    /// The keys that a render is detecting now.
    pending: Vec<DefectKey>,
}

impl CacheState {
    /// The mask of `key`, made the most recent; or `None`.
    fn get(&mut self, key: &DefectKey) -> Option<Arc<DustMask>> {
        let position = self.entries.iter().position(|(cached, _)| cached == key)?;
        let entry = self.entries.remove(position)?;
        let mask = Arc::clone(&entry.1);
        self.entries.push_front(entry);
        Some(mask)
    }

    /// Keeps `mask` as the most recent entry and drops the oldest one past
    /// the limit.
    fn insert(&mut self, key: DefectKey, mask: Arc<DustMask>) {
        self.entries.retain(|(cached, _)| *cached != key);
        self.entries.push_front((key, mask));
        self.entries.truncate(DEFECT_CACHE_SIZE);
    }
}

impl DefectCache {
    /// The mask of `key`: from the cache, from the render that detects it
    /// now, or from `detect`. `on_miss` runs first when the mask is not in
    /// the cache, so the caller can tell that the render waits.
    pub fn get_or_detect(
        &self,
        key: &DefectKey,
        on_miss: impl FnOnce(),
        detect: impl FnOnce() -> DustMask,
    ) -> Arc<DustMask> {
        let mut state = self.lock();
        if let Some(mask) = state.get(key) {
            return mask;
        }
        on_miss();
        while state.pending.contains(key) {
            state = self
                .detected
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
        // The other render can have failed: then this one detects.
        if let Some(mask) = state.get(key) {
            return mask;
        }
        state.pending.push(key.clone());
        drop(state);
        // The guard clears the pending key also after a panic in `detect`,
        // so no render waits forever.
        let guard = Pending { cache: self, key };
        let mask = Arc::new(detect());
        self.lock().insert(key.clone(), Arc::clone(&mask));
        drop(guard);
        mask
    }

    /// A panic between the lock and the unlock leaves a valid state, so a
    /// poisoned lock is safe to use.
    fn lock(&self) -> MutexGuard<'_, CacheState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A detection in work: its end clears the pending key and wakes the
/// waiting renders.
struct Pending<'a> {
    cache: &'a DefectCache,
    key: &'a DefectKey,
}

impl Drop for Pending<'_> {
    fn drop(&mut self) {
        self.cache
            .lock()
            .pending
            .retain(|pending| pending != self.key);
        self.cache.detected.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LANDSCAPE: (usize, usize) = (300, 200);
    const PORTRAIT: (usize, usize) = (200, 300);
    const SQUARE: (usize, usize) = (200, 200);

    #[test]
    fn film_axis_of_35mm_is_the_long_side_of_the_frame() {
        let axis = |frame| film_axis(FilmFormat::Mm35, frame, PORTRAIT);
        assert_eq!(axis(LANDSCAPE), FilmAxis::Horizontal);
        assert_eq!(axis(PORTRAIT), FilmAxis::Vertical);
    }

    #[test]
    fn film_axis_of_6x7_is_the_long_side_of_the_frame() {
        let axis = |frame| film_axis(FilmFormat::Mm67, frame, PORTRAIT);
        assert_eq!(axis(LANDSCAPE), FilmAxis::Horizontal);
        assert_eq!(axis(PORTRAIT), FilmAxis::Vertical);
    }

    #[test]
    fn film_axis_of_6x9_is_the_long_side_of_the_frame() {
        let axis = |frame| film_axis(FilmFormat::Mm69, frame, PORTRAIT);
        assert_eq!(axis(LANDSCAPE), FilmAxis::Horizontal);
        assert_eq!(axis(PORTRAIT), FilmAxis::Vertical);
    }

    #[test]
    fn film_axis_of_645_is_the_short_side_of_the_frame() {
        let axis = |frame| film_axis(FilmFormat::Mm645, frame, LANDSCAPE);
        assert_eq!(axis(LANDSCAPE), FilmAxis::Vertical);
        assert_eq!(axis(PORTRAIT), FilmAxis::Horizontal);
    }

    #[test]
    fn film_axis_of_6x6_is_the_long_side_of_the_scan() {
        let axis = |scan| film_axis(FilmFormat::Mm66, SQUARE, scan);
        assert_eq!(axis(LANDSCAPE), FilmAxis::Horizontal);
        assert_eq!(axis(PORTRAIT), FilmAxis::Vertical);
    }

    /// A 24 MP scan.
    const SCAN: (usize, usize) = (6000, 4000);

    fn roll(format: FilmFormat) -> Roll {
        Roll::new(FilmType::C41, format, vec![Frame::new(1, "1.raf")])
    }

    /// A centered rectangle of `width` × `height` pixels in [`SCAN`].
    fn centered(width: f32, height: f32) -> NormRect {
        let (width, height) = (width / SCAN.0 as f32, height / SCAN.1 as f32);
        NormRect {
            x: (1.0 - width) / 2.0,
            y: (1.0 - height) / 2.0,
            width,
            height,
        }
    }

    /// A roll with a detected image area of `width` × `height` pixels.
    fn detected_roll(format: FilmFormat, width: f32, height: f32, fallback: &[Side]) -> Roll {
        let area = centered(width, height);
        let (right, bottom) = (area.x + area.width, area.y + area.height);
        let mut roll = roll(format);
        roll.frames[0].geometry = Some(FrameGeometry {
            quad: [
                [area.x, area.y],
                [right, area.y],
                [right, bottom],
                [area.x, bottom],
            ],
            fallback_sides: fallback.to_vec(),
            ..FrameGeometry::for_test(area, 0.0)
        });
        roll
    }

    #[track_caller]
    fn assert_scale(roll: &Roll, factor: f32, source: ScaleSource) {
        let (scale, found) = film_scale(roll, &roll.frames[0], SCAN);
        assert_eq!(found, source);
        assert!((scale.factor() - factor).abs() < 0.005, "{scale:?}");
    }

    #[test]
    fn a_35mm_area_that_fills_the_scan_has_the_reference_scale() {
        let roll = detected_roll(FilmFormat::Mm35, 6000.0, 4000.0, &[]);
        assert_scale(&roll, 1.0, ScaleSource::Geometry);
    }

    #[test]
    fn a_6x6_area_has_a_smaller_scale() {
        let roll = detected_roll(FilmFormat::Mm66, 4000.0, 4000.0, &[]);
        assert_scale(&roll, 0.43, ScaleSource::Geometry);
    }

    #[test]
    fn a_6x9_area_has_a_smaller_scale() {
        let roll = detected_roll(FilmFormat::Mm69, 6000.0, 4000.0, &[]);
        assert_scale(&roll, 0.43, ScaleSource::Geometry);
    }

    #[test]
    fn a_long_side_from_a_fallback_leaves_only_the_short_side() {
        // The right side is at the scan border, not at the image edge.
        let roll = detected_roll(FilmFormat::Mm35, 6000.0, 3200.0, &[Side::Right]);
        assert_scale(&roll, 0.8, ScaleSource::Geometry);
    }

    #[test]
    fn scales_that_differ_by_10_percent_use_the_long_side() {
        let roll = detected_roll(FilmFormat::Mm35, 6000.0, 3600.0, &[]);
        assert_scale(&roll, 1.0, ScaleSource::Geometry);
    }

    #[test]
    fn a_crop_with_the_format_aspect_ratio_gives_the_scale_without_geometry() {
        let mut roll = roll(FilmFormat::Mm35);
        roll.frames[0].overrides.crop = Some(centered(0.9 * 4500.0, 0.9 * 3000.0));
        roll.detect_params.inner_margin = 0.05;
        assert_scale(&roll, 0.75, ScaleSource::Crop);
    }

    #[test]
    fn a_crop_of_a_detail_leaves_the_scan_size() {
        let mut roll = roll(FilmFormat::Mm35);
        roll.frames[0].overrides.crop = Some(centered(2000.0, 2000.0));
        assert_scale(&roll, 1.0, ScaleSource::ScanSize);
    }

    #[test]
    fn an_area_from_fallbacks_only_is_not_a_measurement() {
        let mut roll = detected_roll(
            FilmFormat::Mm35,
            6000.0,
            3200.0,
            &[Side::Right, Side::Bottom],
        );
        roll.frames[0].overrides.crop = Some(centered(2000.0, 2000.0));
        assert_scale(&roll, 1.0, ScaleSource::ScanSize);
    }

    #[test]
    fn a_moved_image_area_gives_a_new_key() {
        // The crop of the user stays, so only the scale changes the key.
        let key = |width, height| {
            let mut roll = detected_roll(FilmFormat::Mm35, width, height, &[]);
            roll.frames[0].overrides.crop = Some(centered(3000.0, 2000.0));
            roll.frames[0].overrides.rotation = Some(0.0);
            scaled_key(&roll)
        };
        assert_eq!(key(5400.0, 3600.0), key(5400.0, 3600.0));
        assert_ne!(key(5400.0, 3600.0), key(5100.0, 3400.0));
    }

    fn key(number: u32) -> DefectKey {
        let mut roll = roll(FilmFormat::Mm35);
        roll.frames[0] = Frame::new(number, format!("{number}.raf"));
        scaled_key(&roll)
    }

    /// The key of the frame of `roll` with its pixel scale in [`SCAN`].
    fn scaled_key(roll: &Roll) -> DefectKey {
        let frame = &roll.frames[0];
        let (scale, _) = film_scale(roll, frame, SCAN);
        DefectKey::new(roll, frame, DefectSettings::default(), scale)
    }

    /// Gets the mask of `key`; returns `true` if it was detected.
    fn detects(cache: &DefectCache, key: &DefectKey) -> bool {
        let detected = std::cell::Cell::new(false);
        cache.get_or_detect(
            key,
            || {},
            || {
                detected.set(true);
                DustMask::default()
            },
        );
        detected.get()
    }

    #[test]
    fn the_cache_drops_the_least_recent_mask_past_its_limit() {
        let cache = DefectCache::default();
        for number in 0..DEFECT_CACHE_SIZE as u32 {
            assert!(detects(&cache, &key(number)));
        }
        // A read makes the first mask the most recent one.
        assert!(!detects(&cache, &key(0)));

        assert!(detects(&cache, &key(99)));

        assert!(!detects(&cache, &key(0)));
        assert!(detects(&cache, &key(1)));
    }

    #[test]
    fn a_second_render_waits_for_the_running_detection() {
        let cache = DefectCache::default();
        let count = std::sync::atomic::AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    cache.get_or_detect(
                        &key(1),
                        || {},
                        || {
                            count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                            std::thread::sleep(std::time::Duration::from_millis(50));
                            DustMask::default()
                        },
                    )
                });
            }
        });
        assert_eq!(count.into_inner(), 1);
    }

    #[test]
    fn a_failed_detection_lets_the_next_render_detect() {
        let cache = DefectCache::default();
        let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            cache.get_or_detect(&key(1), || {}, || panic!("detection failed"))
        }));
        assert!(failed.is_err());

        assert!(detects(&cache, &key(1)));
    }
}
