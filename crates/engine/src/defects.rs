//! Automatic defect detection of a frame: the film axis that the detector
//! needs, and the cache of the detected masks.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use inverso_core::{DefectSettings, NormRect};
use inverso_project::{FilmFormat, FilmType, Frame, Roll};
use inverso_retouch::{DustMask, FilmAxis};

use crate::params::effective_params;

/// Largest number of detected masks that the engine keeps. A detection
/// takes about 2 s at 24 MP, and a viewer goes back and forth between a few
/// frames. The masks are run-length data, so they are small.
const DEFECT_CACHE_SIZE: usize = 8;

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

/// Everything that changes the detection of one frame, besides the scan
/// file contents.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DefectKey {
    source: PathBuf,
    flat_field: Option<PathBuf>,
    crop: Option<(NormRect, f32)>,
    film: FilmType,
    format: FilmFormat,
    settings: DefectSettings,
}

impl DefectKey {
    /// The key of `frame`, or `None` if its detection is off.
    pub fn of(roll: &Roll, frame: &Frame) -> Option<Self> {
        Some(Self {
            settings: frame.overrides.defects?,
            source: frame.source.clone(),
            flat_field: roll.flat_field.clone(),
            crop: effective_params(roll, frame).crop,
            film: roll.film,
            format: roll.format,
        })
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

    fn key(number: u32) -> DefectKey {
        let mut roll = Roll::new(
            FilmType::C41,
            FilmFormat::Mm35,
            vec![Frame::new(number, format!("{number}.raf"))],
        );
        roll.frames[0].overrides.defects = Some(DefectSettings::default());
        DefectKey::of(&roll, &roll.frames[0]).unwrap()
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
