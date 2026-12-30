//! The conversion inputs of the thumbnails of a roll or a session. After an
//! edit, a thumbnail then needs only the conversion, not a decode of its file.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::frame_cache::{ConversionInput, InputKey};

/// Largest size of all images in a cache: about 300 images of 320 pixels.
const MAX_IMAGE_BYTES: usize = 256_000_000;

/// The thumbnail inputs of one roll. Clones share them, so engines that get
/// the same cache (see [`crate::Engine::with_thumbnail_cache`]) do not decode
/// the scans again. The memory is free when the last clone is dropped.
#[derive(Clone, Debug, Default)]
pub struct ThumbnailCache(pub(crate) Arc<InputCache<InputKey>>);

/// At most one conversion input for each image, by the index of the image in
/// its roll or session. The key `K` holds every setting that changes the input.
#[derive(Debug)]
pub(crate) struct InputCache<K> {
    entries: Mutex<HashMap<usize, (K, Arc<ConversionInput>)>>,
    max_bytes: usize,
}

impl<K> Default for InputCache<K> {
    fn default() -> Self {
        Self::with_max_bytes(MAX_IMAGE_BYTES)
    }
}

impl<K> InputCache<K> {
    /// A cache whose images use at most `max_bytes`.
    pub fn with_max_bytes(max_bytes: usize) -> Self {
        Self {
            entries: Mutex::default(),
            max_bytes,
        }
    }

    /// No operation panics between two changes of the map, so a poisoned lock
    /// is safe to use.
    fn lock(&self) -> MutexGuard<'_, HashMap<usize, (K, Arc<ConversionInput>)>> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl<K: PartialEq> InputCache<K> {
    /// The input of the image at `index`, if it was made with `key`.
    pub fn get(&self, index: usize, key: &K) -> Option<Arc<ConversionInput>> {
        let entries = self.lock();
        let (cached, input) = entries.get(&index)?;
        (cached == key).then(|| Arc::clone(input))
    }

    /// Replaces the input of the image at `index`. If `input` does not fit in
    /// the memory limit, the image has no entry and decodes at each render.
    pub fn insert(&self, index: usize, key: K, input: Arc<ConversionInput>) {
        let mut entries = self.lock();
        entries.remove(&index);
        let used: usize = entries.values().map(|(_, input)| image_bytes(input)).sum();
        if used + image_bytes(&input) <= self.max_bytes {
            entries.insert(index, (key, input));
        }
    }
}

fn image_bytes(input: &ConversionInput) -> usize {
    size_of_val(input.frame.image.data())
}

#[cfg(test)]
mod tests {
    use std::fs::{self, File};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::AtomicBool;
    use std::time::{Duration, SystemTime};

    use inverso_core::color::srgb_encode;
    use inverso_core::test_utils::speckled_negative;
    use inverso_core::{
        DefectSettings, DensityRange, EndPoints, FilmBase, LinearImage, NegativeParams, NormRect,
        Sensitivity,
    };
    use inverso_io::ExportOptions;
    use inverso_project::{
        DustSpot, FilmFormat, FilmType, Frame, Orientation, PrintSession, Roll, SessionPhoto,
    };

    use super::*;
    use crate::{Engine, PRINT_ENGINE, SessionEngine, decode_log};

    const SCAN: (usize, usize) = (240, 160);
    const LONG_SIDE: usize = 60;
    /// The bytes of one thumbnail input of a full scan.
    const INPUT_BYTES: usize = 60 * 40 * 3 * size_of::<f32>();
    const ALL: [usize; 3] = [0, 1, 2];
    const CROP: NormRect = NormRect {
        x: 0.1,
        y: 0.1,
        width: 0.8,
        height: 0.8,
    };

    /// Three scans with a speck at a different position, as sRGB TIFF files in
    /// a new folder.
    fn image_files(name: &str) -> [PathBuf; 3] {
        let dir = std::env::temp_dir().join(format!("inverso-engine-thumbnail-cache-{name}"));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        ALL.map(|index| {
            let path = dir.join(format!("{index}.tif"));
            write_image(&path, 40.5 + 50.0 * index as f32);
            path
        })
    }

    fn write_image(path: &Path, speck: f32) {
        let (width, height) = SCAN;
        let base = FilmBase::try_new([0.8, 0.5, 0.3]).unwrap();
        let negative = speckled_negative(width, height, &base, &[(speck, 50.5)], 2.0, 1.0);
        let data = negative.rows().flatten().map(|&v| srgb_encode(v)).collect();
        let encoded = LinearImage::try_new(width, height, data).unwrap();
        inverso_io::export(&encoded, &ExportOptions::default(), None, path, &[]).unwrap();
    }

    /// An analyzed roll of `film`.
    fn roll(film: FilmType, name: &str) -> Roll {
        let frames = (1..)
            .zip(image_files(name))
            .map(|(number, path)| Frame::new(number, path))
            .collect();
        let mut roll = Roll::new(film, FilmFormat::Mm35, frames);
        let range = DensityRange::new(0.2, 1.4);
        let (film_base, end_points) = match film {
            FilmType::C41 => (
                FilmBase::try_new([0.8, 0.5, 0.3]),
                EndPoints::Rgb([range; 3]),
            ),
            FilmType::Bw => (FilmBase::try_gray(0.5), EndPoints::Gray(range)),
            FilmType::E6 => (
                FilmBase::try_new([0.01; 3]),
                EndPoints::Rgb([DensityRange::new(-2.0, 0.0); 3]),
            ),
        };
        roll.negative = Some(NegativeParams {
            film_base: film_base.unwrap(),
            end_points,
            reference_exposure: None,
        });
        roll
    }

    fn session(name: &str) -> PrintSession {
        let photos = image_files(name).map(SessionPhoto::new);
        PrintSession::new(PRINT_ENGINE, photos.to_vec())
    }

    /// The thumbnails that `render` gives, by index; `None` for a failure.
    fn collect<E>(
        render: impl FnOnce(&(dyn Fn(usize, Result<LinearImage, E>) + Sync)),
    ) -> [Option<LinearImage>; 3] {
        let images = Mutex::new([const { None }; 3]);
        render(&|index, result| images.lock().unwrap()[index] = result.ok());
        images.into_inner().unwrap()
    }

    fn roll_thumbnails(engine: &Engine, roll: &Roll) -> [Option<LinearImage>; 3] {
        let cancel = AtomicBool::new(false);
        collect(|on_frame| {
            engine
                .render_thumbnails(roll, &ALL, LONG_SIDE, |_| {}, &cancel, on_frame)
                .unwrap();
        })
    }

    fn session_thumbnails(
        engine: &SessionEngine,
        session: &PrintSession,
    ) -> [Option<LinearImage>; 3] {
        let cancel = AtomicBool::new(false);
        collect(|on_photo| {
            engine
                .render_thumbnails(session, &ALL, LONG_SIDE, |_| {}, &cancel, on_photo)
                .unwrap();
        })
    }

    fn roll_decodes(roll: &Roll) -> [usize; 3] {
        ALL.map(|index| decode_log::count(&roll.frames[index].source))
    }

    fn session_decodes(session: &PrintSession) -> [usize; 3] {
        ALL.map(|index| decode_log::count(&session.photos[index].path))
    }

    #[test]
    fn conversion_settings_render_the_roll_without_a_decode() {
        let mut roll = roll(FilmType::C41, "conversion");
        let engine = Engine::default();
        roll_thumbnails(&engine, &roll);
        assert_eq!(roll_decodes(&roll), [1; 3]);

        roll.curve.filmic.contrast *= 1.2;
        for frame in &mut roll.frames {
            frame.overrides.exposure = Some(0.5);
            frame.overrides.temperature = Some(-10.0);
            frame.overrides.film_base = Some(FilmBase::try_new([0.7, 0.5, 0.3]).unwrap());
            frame.overrides.mirror = true;
            frame.overrides.orientation = Some(Orientation::Cw90);
        }
        let cached = roll_thumbnails(&engine, &roll);

        assert_eq!(roll_decodes(&roll), [1; 3]);
        assert!(cached.iter().all(Option::is_some));
        assert_eq!(cached, roll_thumbnails(&Engine::default(), &roll));
    }

    #[test]
    fn a_new_input_setting_decodes_only_its_frame() {
        type Change = fn(&mut Frame);
        let changes: [(&str, Change); 4] = [
            ("crop", |frame| frame.overrides.crop = Some(CROP)),
            ("rotation", |frame| {
                frame.overrides.rotation = Some(2.0);
            }),
            ("dust", |frame| {
                frame.overrides.manual_dust.added.push(DustSpot {
                    x: 0.4,
                    y: 0.3,
                    radius: 0.02,
                });
            }),
            ("defects", |frame| {
                frame.overrides.defects = Some(DefectSettings::all(Sensitivity::default()));
            }),
        ];
        let mut roll = roll(FilmType::C41, "input");
        let engine = Engine::default();
        roll_thumbnails(&engine, &roll);

        for (decodes, (name, change)) in (2..).zip(changes) {
            change(&mut roll.frames[1]);
            let changed = roll_thumbnails(&engine, &roll);
            assert_eq!(roll_decodes(&roll), [1, decodes, 1], "{name}");
            assert_eq!(changed, roll_thumbnails(&engine, &roll), "{name}");
            assert_eq!(roll_decodes(&roll), [1, decodes, 1], "{name}: kept");
        }
    }

    #[test]
    fn cached_thumbnails_of_each_film_are_identical_to_new_ones() {
        for film in [FilmType::C41, FilmType::Bw, FilmType::E6] {
            let mut roll = roll(film, &format!("identical-{film:?}"));
            let engine = Engine::default();
            roll_thumbnails(&engine, &roll);
            for frame in &mut roll.frames {
                frame.overrides.exposure = Some(0.3);
                frame.overrides.gray_world = Some(film == FilmType::E6);
            }

            let cached = roll_thumbnails(&engine, &roll);

            assert_eq!(roll_decodes(&roll), [1; 3], "{film:?}");
            assert!(cached.iter().all(Option::is_some), "{film:?}");
            assert_eq!(
                cached,
                roll_thumbnails(&Engine::default(), &roll),
                "{film:?}"
            );
        }
    }

    #[test]
    fn a_full_cache_takes_no_more_frames_and_all_frames_render() {
        let roll = roll(FilmType::C41, "limit");
        let cache = ThumbnailCache(Arc::new(InputCache::with_max_bytes(2 * INPUT_BYTES)));
        let engine = Engine::default().with_thumbnail_cache(cache.clone());

        let first = roll_thumbnails(&engine, &roll);
        assert_eq!(cache.0.lock().len(), 2);
        let second = roll_thumbnails(&engine, &roll);

        assert_eq!(cache.0.lock().len(), 2);
        assert_eq!(roll_decodes(&roll).iter().sum::<usize>(), 3 + 1);
        assert!(first.iter().all(Option::is_some));
        assert_eq!(first, second);
    }

    #[test]
    fn a_failed_frame_decodes_again_at_the_next_render() {
        let roll = roll(FilmType::C41, "failure");
        let source = &roll.frames[1].source;
        let hidden = source.with_extension("hidden");
        fs::rename(source, &hidden).unwrap();
        let engine = Engine::default();
        let missing = roll_thumbnails(&engine, &roll);
        assert_eq!(missing.map(|image| image.is_some()), [true, false, true]);

        fs::rename(&hidden, source).unwrap();

        assert!(roll_thumbnails(&engine, &roll).iter().all(Option::is_some));
        assert_eq!(roll_decodes(&roll), [1, 2, 1]);
    }

    #[test]
    fn print_settings_render_the_session_without_a_decode() {
        let mut session = session("print");
        let engine = SessionEngine::default();
        session_thumbnails(&engine, &session);

        session.settings.print.exposure += 0.5;
        session.photos[0].geometry.mirror = true;
        session.photos[2].geometry.orientation = Orientation::Cw90;
        let cached = session_thumbnails(&engine, &session);

        assert_eq!(session_decodes(&session), [1; 3]);
        assert!(cached.iter().all(Option::is_some));
        assert_eq!(
            cached,
            session_thumbnails(&SessionEngine::default(), &session)
        );
    }

    #[test]
    fn a_new_crop_or_a_new_file_decodes_only_its_photo() {
        let mut session = session("geometry");
        let engine = SessionEngine::default();
        let first = session_thumbnails(&engine, &session);

        session.photos[1].geometry.crop = Some(CROP);
        session_thumbnails(&engine, &session);
        assert_eq!(session_decodes(&session), [1, 2, 1], "crop");
        session.photos[1].geometry.rotation = 2.0;
        session_thumbnails(&engine, &session);
        assert_eq!(session_decodes(&session), [1, 3, 1], "rotation");

        let path = &session.photos[0].path;
        write_image(path, 200.5);
        // The clock of the file system can be too coarse for two writes.
        let later = SystemTime::now() + Duration::from_secs(10);
        File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(later)
            .unwrap();
        let changed = session_thumbnails(&engine, &session);
        assert_eq!(session_decodes(&session), [2, 3, 1], "file");
        assert_ne!(changed[0], first[0]);
    }

    #[test]
    fn released_session_thumbnails_decode_again() {
        let session = session("release");
        let mut engine = SessionEngine::default();
        session_thumbnails(&engine, &session);

        engine.release_thumbnails();

        session_thumbnails(&engine, &session);
        assert_eq!(session_decodes(&session), [2; 3]);
    }
}
