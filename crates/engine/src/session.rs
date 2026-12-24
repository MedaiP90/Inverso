//! The operations on a session of digital photos: preview, thumbnails, and
//! export.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Instant, SystemTime};

use inverso_core::{
    CameraImage, CropGeometry, LinearImage, NormRect, PrintSettings, crop_rotate, downscale, orient,
};
use inverso_io::{ExportOptions, WhiteBalance};
use inverso_print::{
    Film, LutCache, LutSize, PreviewLut, PrintError, PrintOutput, Printer, auto_exposure,
    digital_matrix, input_matrix, simulation_text,
};
use inverso_project::{PhotoGeometry, PrintSession, SessionPhoto, SessionSettings};

use crate::engine::{
    EngineOptions, ExportJob, ExportReport, Progress, Step, check_cancel, frame_format, run_frames,
};
use crate::error::{EngineError, FrameError, FrameFailure};
use crate::file_name::{FileNameValues, unique_names};
use crate::frame_cache::ConversionInput;
use crate::params::FULL_SCAN;
use crate::pipeline::{RenderSize, Rendered};
use crate::print_part::{EffectsView, PrintPart};
use crate::view::PrintView;

/// Largest print that the export makes, in pixels after the crop. A print needs
/// about 140 bytes for each pixel, so this one needs about 14 GB.
///
/// shortcut: a fixed limit does not know the memory of the computer; compare with
/// the free memory if exports fail on small computers.
pub const MAX_PRINT_PIXELS: usize = 100_000_000;
/// A print with more pixels than this one needs more than 7 GB of memory. The app
/// shows a warning.
pub const LARGE_PRINT_PIXELS: usize = 50_000_000;

/// Runs the operations on a session. It keeps the decoded photo on screen, the
/// last LUTs, and the exposure of each photo, so a new setting needs no new
/// decode. Clones share them.
#[derive(Clone, Debug, Default)]
pub struct SessionEngine {
    measurements: PhotoMeasurements,
    luts: Arc<Mutex<LutCache>>,
    on_screen: Arc<Mutex<Option<PhotoOnScreen>>>,
    /// Held during a render with all effects. All screens share it, so the
    /// memory of only one such render is in use.
    effects: Arc<Mutex<()>>,
}

impl SessionEngine {
    /// An engine for a screen that shows one photo. It shares the exposures and
    /// the LUTs with this engine. The decoded photo is its own, so its memory is
    /// free when the screen closes.
    #[must_use]
    pub fn for_screen(&self) -> Self {
        Self {
            on_screen: Arc::default(),
            ..self.clone()
        }
    }

    /// The print of the photo at `index` with the colors of its film and paper,
    /// but without grain, halation, and other effects.
    ///
    /// Only another photo is decoded. A new crop or `size` makes a new input,
    /// and a new film, paper, print light, or `lut_size` makes a new LUT. All
    /// other settings change neither of them.
    ///
    /// The locks stay held during the work. Thus do not call this from a rayon
    /// task.
    ///
    /// # Errors
    ///
    /// Returns an error if the index is out of range, if the film or the paper
    /// is unknown, or if the photo cannot be decoded.
    pub fn view(
        &self,
        session: &PrintSession,
        index: usize,
        size: RenderSize,
        lut_size: LutSize,
    ) -> Result<PrintView, EngineError> {
        let photo = photo_at(session, index)?;
        let settings = session.effective_settings(photo).print;
        // A panic leaves the two caches in a usable state, so a poisoned lock
        // is safe to use.
        let lut = self
            .luts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .lut(&settings, lut_size)?;
        self.with_photo(&photo.path, |current| {
            let input = current.input(&photo.geometry, size);
            let exposure = current.photo.auto_exposure;
            print_view(input, exposure, &photo.geometry, &settings, lut)
        })
    }

    /// The digital photo at `index` in sRGB, without a film and a paper. It has
    /// the white balance, the exposure, the geometry, and the size of
    /// [`SessionEngine::view`]. The locks are the same too.
    ///
    /// # Errors
    ///
    /// Returns an error if the index is out of range or if the photo cannot be
    /// decoded.
    pub fn digital_view(
        &self,
        session: &PrintSession,
        index: usize,
        size: RenderSize,
    ) -> Result<PrintView, EngineError> {
        let photo = photo_at(session, index)?;
        let settings = session.effective_settings(photo).print;
        self.with_photo(&photo.path, |current| {
            let input = current.input(&photo.geometry, size);
            let exposure = current.photo.auto_exposure;
            let matrix = digital_matrix(input.camera_to_xyz, &settings, exposure);
            let orientation = orientation(&photo.geometry);
            PrintView::new(input, PreviewLut::digital(), matrix, orientation)
        })
    }

    /// Prints `part` of the photo at `index` in sRGB with all effects, mirrored
    /// and turned. The random pattern of the grain and the glare is different
    /// from the export.
    ///
    /// `scale` is the number of screen pixels for each pixel of the photo. Below
    /// 1.0, the photo is made smaller before the print, which needs much less
    /// time. The effects keep their size on the film. A scale above 1.0 gives the
    /// full resolution.
    ///
    /// The render cannot stop. A second call waits for the end of the first one.
    /// Thus do not call this from a rayon task.
    ///
    /// # Errors
    ///
    /// Returns an error if the index is out of range, if `part` is empty or not
    /// inside the print, if the film or the paper is unknown, or if the photo
    /// cannot be decoded.
    pub fn effects_view(
        &self,
        session: &PrintSession,
        index: usize,
        part: PrintPart,
        scale: f32,
    ) -> Result<EffectsView, EngineError> {
        let photo = photo_at(session, index)?;
        let settings = session.effective_settings(photo);
        // The lock guards no data, so a poisoned lock is safe to use.
        let _one_render = self.effects.lock().unwrap_or_else(PoisonError::into_inner);
        let (input, auto_exposure, photo_long_side) = self.with_photo(&photo.path, |current| {
            (
                current.input(&photo.geometry, RenderSize::Full),
                current.photo.auto_exposure,
                long_side(&current.photo.image.image),
            )
        })?;
        let image = &input.frame.image;
        let size = (image.width(), image.height());
        let (mirror, quarter_turns) = orientation(&photo.geometry);
        let print_size = if quarter_turns % 2 == 1 {
            (size.1, size.0)
        } else {
            size
        };
        if !part.is_inside(print_size) {
            return Err(EngineError::PrintPart);
        }

        let photo_mm = film_long_side_mm(&settings);
        let part = part.with_border(print_size, photo_long_side as f32 / photo_mm);
        let source = part
            .before_orientation(size, (mirror, quarter_turns))
            .cut(image);
        let pixels = (part.long_side() as f32 * scale).round().max(1.0) as usize;
        let source = if pixels < part.long_side() {
            downscale(&source, pixels)
        } else {
            source
        };
        let output = PrintOutput {
            film_long_side_mm: photo_mm * part.long_side() as f32 / photo_long_side as f32,
            photo_scale: long_side(&source) as f32 / part.long_side() as f32,
            ..PrintOutput::default()
        };
        let source = CameraImage {
            image: source,
            camera_to_xyz: input.camera_to_xyz,
        };
        let print = Printer::new(&settings.print, &output)?.print(source, auto_exposure)?;
        Ok(EffectsView {
            part,
            picture: orient(print, mirror, quarter_turns),
        })
    }

    /// Runs `work` on the decoded photo of the file at `path`. It decodes the
    /// file only if another photo was on screen.
    fn with_photo<T>(
        &self,
        path: &Path,
        work: impl FnOnce(&mut PhotoOnScreen) -> T,
    ) -> Result<T, EngineError> {
        let mut on_screen = self
            .on_screen
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let current = match on_screen.take() {
            Some(current) if current.path == path => current,
            other => {
                // Free the old photo before the new one takes memory.
                drop(other);
                PhotoOnScreen::load(path, &self.measurements)?
            }
        };
        Ok(work(on_screen.insert(current)))
    }

    /// Renders the thumbnails of the photos at `photos` (indices in the session)
    /// with `long_side` pixels on the long side, in parallel. They have the colors
    /// of [`SessionEngine::view`] with a draft LUT.
    ///
    /// `on_photo` gets the index and the result of each photo as soon as it is
    /// ready, so in no fixed order. A photo that fails does not stop the others. A
    /// photo does not start after `cancel` is set.
    ///
    /// # Errors
    ///
    /// Returns an error before the first photo if an index is out of range or if a
    /// film or a paper is unknown. Returns [`EngineError::Cancelled`] if `cancel`
    /// stopped the work before all photos.
    pub fn render_thumbnails(
        &self,
        session: &PrintSession,
        photos: &[usize],
        long_side: usize,
        progress: impl Fn(Progress) + Sync,
        cancel: &AtomicBool,
        on_photo: impl Fn(usize, Result<LinearImage, FrameError>) + Sync,
    ) -> Result<(), EngineError> {
        // Made before the parallel part: a lock on a shared cache could block the
        // threads that calculate a LUT.
        let mut cache = LutCache::default();
        let mut prints = HashMap::with_capacity(photos.len());
        for &index in photos {
            check_cancel(cancel)?;
            let photo = photo_at(session, index)?;
            let settings = session.effective_settings(photo).print;
            let lut = cache.lut(&settings, LutSize::Draft)?;
            prints.insert(index, (photo, settings, lut));
        }
        let max_parallel = EngineOptions::default().max_parallel_frames;
        let results = run_frames(
            max_parallel,
            Step::Thumbnails,
            photos,
            &progress,
            cancel,
            |index| {
                let (photo, settings, lut) = &prints[&index];
                let thumbnail = Photo::load(&photo.path, &self.measurements).map(|loaded| {
                    let geometry = &photo.geometry;
                    let input =
                        Arc::new(loaded.view_input(geometry, RenderSize::LongSide(long_side)));
                    print_view(input, loaded.auto_exposure, geometry, settings, lut.clone())
                        .render()
                });
                on_photo(index, thumbnail);
            },
        );
        if results.len() < photos.len() {
            return Err(EngineError::Cancelled);
        }
        Ok(())
    }

    /// The number of pixels that an export of `photo` prints, after its crop.
    /// `None` if no operation of this engine decoded the photo before.
    pub fn print_pixels(&self, photo: &SessionPhoto) -> Option<usize> {
        let (width, height) = self.measurements.size(&photo.path)?;
        let rect = photo.geometry.crop.unwrap_or(FULL_SCAN);
        let print = CropGeometry::new(width, height, rect, photo.geometry.rotation);
        Some(print.width * print.height)
    }

    /// Prints the photos at `photos` (indices in the session) with all effects and
    /// writes the files.
    ///
    /// One photo is in work at a time, because a photo of 24 megapixels needs
    /// about 3 GB of memory. A photo that fails does not stop the others. The
    /// function checks `cancel` before each photo and between its steps; a photo
    /// that is not complete then gives no file. A photo with more than
    /// [`MAX_PRINT_PIXELS`] after its crop fails before its print.
    ///
    /// The files keep the camera, exposure, date, and author of the photo, and
    /// their description names the simulated film and paper.
    ///
    /// In the file names, `{film}` is the simulated film of the photo and
    /// `{number}` is the position in the session, from 1. A session is not a roll,
    /// so `{roll}` is empty and the `roll_name` of `job` is not used.
    ///
    /// # Errors
    ///
    /// Returns an error before the first photo if an index is out of range, if a
    /// film, a paper, or the color space cannot be used, if the settings cannot
    /// make a file, or if the output folder cannot be created.
    pub fn export(
        &self,
        session: &PrintSession,
        photos: &[usize],
        job: &ExportJob,
        progress: impl Fn(Progress),
        cancel: &AtomicBool,
    ) -> Result<ExportReport, EngineError> {
        let photo_export = PhotoExport {
            options: job.settings.options(false),
            long_side: job.settings.long_side.map(|side| side.get() as usize),
            sources: session.photos.iter().map(|p| p.path.as_path()).collect(),
            measurements: &self.measurements,
            cancel,
        };
        let mut prints = Vec::with_capacity(photos.len());
        for &index in photos {
            let photo = photo_at(session, index)?;
            let settings = session.effective_settings(photo);
            Printer::check(&settings.print, &photo_export.output(&settings, 1.0))?;
            prints.push((index, photo, settings));
        }
        let options = &photo_export.options;
        options.validate().map_err(EngineError::ExportSettings)?;
        let paths = output_paths(&prints, job, options.format.extension())?;
        fs::create_dir_all(&job.folder).map_err(|source| EngineError::OutputDir {
            path: job.folder.clone(),
            source,
        })?;

        let mut report = ExportReport::default();
        let total = prints.len();
        for (done, ((index, photo, settings), path)) in (1..).zip(prints.into_iter().zip(paths)) {
            if photo_export.is_cancelled() {
                report.cancelled = true;
                break;
            }
            match photo_export.run(photo, &settings, &path) {
                Ok(Outcome::Written) => report.written.push(path),
                Ok(Outcome::Cancelled) => {
                    report.cancelled = true;
                    break;
                }
                Err(error) => {
                    tracing::warn!(index, %error, "photo failed");
                    report.failures.push(FrameFailure { index, error });
                }
            }
            progress(Progress {
                step: Step::Export,
                done,
                total,
            });
        }
        Ok(report)
    }
}

/// The path of a photo and the time of its last change, so a file that another
/// program replaced is measured again.
type FileVersion = (PathBuf, Option<SystemTime>);

fn file_version(path: &Path) -> FileVersion {
    let modified = fs::metadata(path).and_then(|data| data.modified()).ok();
    (path.to_owned(), modified)
}

/// What the first decode of a photo tells about it.
#[derive(Clone, Copy, Debug)]
struct Measurement {
    /// Automatic exposure in stops.
    auto_exposure: f32,
    /// Width and height of the upright photo in pixels.
    size: (usize, usize),
}

/// The measurement of each photo, made one time for each file and then used for
/// the preview, the thumbnails, and the export.
#[derive(Clone, Debug, Default)]
struct PhotoMeasurements(Arc<Mutex<HashMap<FileVersion, Measurement>>>);

impl PhotoMeasurements {
    /// The exposure of `photo`, the full photo of the file at `path`.
    fn of(&self, path: &Path, photo: &CameraImage) -> Result<f32, FrameError> {
        let file = file_version(path);
        if let Some(measured) = self.lock().get(&file) {
            return Ok(measured.auto_exposure);
        }
        // Measured without the lock, because the thumbnails call this from
        // rayon tasks and the measurement uses rayon too.
        let auto_exposure = auto_exposure(photo)?;
        let size = (photo.image.width(), photo.image.height());
        let measured = Measurement {
            auto_exposure,
            size,
        };
        self.lock().insert(file, measured);
        Ok(auto_exposure)
    }

    /// The size of the photo in the file at `path`, if it was decoded before.
    fn size(&self, path: &Path) -> Option<(usize, usize)> {
        let measured = self.lock().get(&file_version(path)).copied()?;
        Some(measured.size)
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<FileVersion, Measurement>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A decoded photo and the input of its last view.
#[derive(Debug)]
struct PhotoOnScreen {
    path: PathBuf,
    photo: Photo,
    input: Option<(InputKey, Arc<ConversionInput>)>,
}

/// Everything that changes the input of a photo: crop, rotation, and size.
type InputKey = (Option<NormRect>, f32, RenderSize);

impl PhotoOnScreen {
    fn load(path: &Path, measurements: &PhotoMeasurements) -> Result<Self, FrameError> {
        Ok(Self {
            path: path.to_owned(),
            photo: Photo::load(path, measurements)?,
            input: None,
        })
    }

    fn input(&mut self, geometry: &PhotoGeometry, size: RenderSize) -> Arc<ConversionInput> {
        let key = (geometry.crop, geometry.rotation, size);
        // `take` frees an old input before the new one takes memory.
        let input = match self.input.take() {
            Some((known, input)) if known == key => input,
            _ => Arc::new(self.photo.view_input(geometry, size)),
        };
        self.input = Some((key, Arc::clone(&input)));
        input
    }
}

/// A decoded photo with the white balance of the camera, upright as its EXIF
/// orientation says.
#[derive(Debug)]
struct Photo {
    image: CameraImage,
    /// Measured on the full photo, so a crop does not change the brightness.
    auto_exposure: f32,
}

impl Photo {
    fn load(path: &Path, measurements: &PhotoMeasurements) -> Result<Self, FrameError> {
        let frame = inverso_io::decode_photo(path, WhiteBalance::AsShot)?;
        let orientation = frame.orientation;
        let image = CameraImage {
            image: orient(
                frame.camera_image.image,
                orientation.mirror,
                orientation.quarter_turns,
            ),
            camera_to_xyz: frame.camera_image.camera_to_xyz,
        };
        let auto_exposure = measurements.of(path, &image)?;
        Ok(Self {
            image,
            auto_exposure,
        })
    }

    fn view_input(&self, geometry: &PhotoGeometry, size: RenderSize) -> ConversionInput {
        let CameraImage {
            image,
            camera_to_xyz,
        } = &self.image;
        let cropped = crop(image, geometry);
        let source = cropped.as_ref().unwrap_or(image);
        let (full_width, full_height) = (source.width(), source.height());
        let image = match size {
            RenderSize::Full => cropped.unwrap_or_else(|| image.clone()),
            RenderSize::LongSide(long_side) => downscale(source, long_side),
        };
        let rendered = Rendered {
            image,
            full_width,
            full_height,
            dust: None,
            gpu_notice: None,
        };
        // The exposure of a photo is in its matrix, so the input has no gain.
        ConversionInput::new(rendered, 1.0, *camera_to_xyz)
    }
}

/// Cuts the crop of `geometry` from `image`, or returns `None` for the full
/// photo. The mirror and the turn are not applied.
fn crop(image: &LinearImage, geometry: &PhotoGeometry) -> Option<LinearImage> {
    if geometry.crop.is_none() && geometry.rotation == 0.0 {
        return None;
    }
    let rect = geometry.crop.unwrap_or(FULL_SCAN);
    Some(crop_rotate(image, rect, geometry.rotation))
}

fn print_view(
    input: Arc<ConversionInput>,
    auto_exposure: f32,
    geometry: &PhotoGeometry,
    settings: &PrintSettings,
    lut: PreviewLut,
) -> PrintView {
    let camera_to_light = input_matrix(input.camera_to_xyz, settings, auto_exposure);
    PrintView::new(input, lut, camera_to_light, orientation(geometry))
}

/// The mirror and the quarter turns of `geometry`.
fn orientation(geometry: &PhotoGeometry) -> (bool, u8) {
    (geometry.mirror, geometry.orientation.quarter_turns())
}

fn photo_at(session: &PrintSession, index: usize) -> Result<&SessionPhoto, EngineError> {
    let count = session.photos.len();
    session
        .photos
        .get(index)
        .ok_or(EngineError::FrameIndex { index, count })
}

/// How the export of one photo ended without an error.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Outcome {
    Written,
    Cancelled,
}

/// What the export of each photo shares.
struct PhotoExport<'a> {
    options: ExportOptions,
    /// Long side of the files, or `None` for the full size.
    long_side: Option<usize>,
    /// All photos of the session: the print of one can have the name of
    /// another.
    sources: Vec<&'a Path>,
    measurements: &'a PhotoMeasurements,
    cancel: &'a AtomicBool,
}

impl PhotoExport<'_> {
    /// Prints `photo` and writes it to `path`, if no cancel comes between two
    /// steps.
    fn run(
        &self,
        photo: &SessionPhoto,
        settings: &SessionSettings,
        path: &Path,
    ) -> Result<Outcome, FrameError> {
        let start = Instant::now();
        let Photo {
            image: CameraImage {
                image,
                camera_to_xyz,
            },
            auto_exposure,
        } = Photo::load(&photo.path, self.measurements)?;
        let full_long_side = long_side(&image);
        let image = crop(&image, &photo.geometry).unwrap_or(image);
        check_print_pixels(image.width() * image.height())?;
        let film_part = long_side(&image) as f32 / full_long_side as f32;
        if self.is_cancelled() {
            return Ok(Outcome::Cancelled);
        }
        let printer = Printer::new(&settings.print, &self.output(settings, film_part))?;
        let input = CameraImage {
            image,
            camera_to_xyz,
        };
        let print = printer.print(input, auto_exposure)?;
        if self.is_cancelled() {
            return Ok(Outcome::Cancelled);
        }
        let PhotoGeometry {
            mirror,
            orientation,
            ..
        } = photo.geometry;
        let print = orient(print, mirror, orientation.quarter_turns());
        // The file was read for the render just now, so this read is fast.
        let metadata = inverso_io::read_photo_info(&photo.path)?
            .print_metadata(&simulation_text(&settings.print)?)
            .map_err(FrameError::Metadata)?;
        inverso_io::export(&print, &self.options, Some(&metadata), path, &self.sources)?;
        tracing::info!(
            photo = %photo.path.display(),
            auto_exposure = %format_args!("{auto_exposure:+.2} stops"),
            seconds = %format_args!("{:.1}", start.elapsed().as_secs_f32()),
            "photo printed"
        );
        Ok(Outcome::Written)
    }

    /// The picture of a crop. `film_part` is its long side as a part of the
    /// long side of the photo: a crop is a smaller piece of the film, so its
    /// grain is larger.
    fn output(&self, settings: &SessionSettings, film_part: f32) -> PrintOutput {
        PrintOutput {
            color_space: self.options.color_space,
            film_long_side_mm: film_long_side_mm(settings) * film_part,
            long_side: self.long_side,
            ..PrintOutput::default()
        }
    }

    fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

/// Long side of a full photo on the simulated film in mm.
fn film_long_side_mm(settings: &SessionSettings) -> f32 {
    let (long_side, _) = frame_format(settings.film_format).size_mm();
    long_side
}

/// Refuses a print that needs too much memory.
fn check_print_pixels(pixels: usize) -> Result<(), FrameError> {
    if pixels > MAX_PRINT_PIXELS {
        return Err(FrameError::PrintTooLarge { pixels });
    }
    Ok(())
}

fn long_side(image: &LinearImage) -> usize {
    image.width().max(image.height())
}

/// The values of the file name template for `photo`, at `index` in its session,
/// with its effective `settings`. A session has no roll, ISO, camera, and date,
/// so these are empty.
///
/// # Errors
///
/// Returns an error if the film is unknown.
pub fn print_name_values(
    index: usize,
    photo: &SessionPhoto,
    settings: &SessionSettings,
) -> Result<FileNameValues, PrintError> {
    let original = photo.path.file_stem().unwrap_or_default();
    Ok(FileNameValues {
        number: index as u32 + 1,
        film: Film::by_id(&settings.print.film)?.name().to_owned(),
        original: original.to_string_lossy().into_owned(),
        ..FileNameValues::default()
    })
}

/// The output file of each print, unique in the export.
fn output_paths(
    prints: &[(usize, &SessionPhoto, SessionSettings)],
    job: &ExportJob,
    extension: &str,
) -> Result<Vec<PathBuf>, EngineError> {
    let mut names = Vec::with_capacity(prints.len());
    for (index, photo, settings) in prints {
        let values = print_name_values(*index, photo, settings)?;
        names.push(job.settings.template.render(&values));
    }
    Ok(unique_names(names)
        .into_iter()
        .map(|name| job.folder.join(format!("{name}.{extension}")))
        .collect())
}

#[cfg(test)]
mod tests {
    use inverso_core::test_utils::gradient_positive;

    use super::*;

    #[test]
    fn a_print_over_the_limit_is_refused() {
        assert!(check_print_pixels(MAX_PRINT_PIXELS).is_ok());
        let error = check_print_pixels(MAX_PRINT_PIXELS + 1_800_000).unwrap_err();
        assert_eq!(
            error.to_string(),
            "the photo is too large to print: 101.8 megapixels, the limit is 100"
        );
    }

    #[test]
    fn cancel_after_the_decode_writes_no_file() {
        let dir = std::env::temp_dir().join("inverso-engine-session-cancel-step");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let options = ExportOptions::default();
        let photo = dir.join("photo.tif");
        inverso_io::export(&gradient_positive(24, 16), &options, None, &photo, &[]).unwrap();
        let export = PhotoExport {
            options,
            long_side: None,
            sources: Vec::new(),
            measurements: &PhotoMeasurements::default(),
            cancel: &AtomicBool::new(true),
        };
        let print = dir.join("print.tif");

        let outcome = export.run(
            &SessionPhoto::new(photo),
            &SessionSettings::default(),
            &print,
        );

        assert_eq!(outcome.unwrap(), Outcome::Cancelled);
        assert!(!print.exists());
    }

    #[test]
    fn all_operations_use_the_exposure_that_was_measured_first() {
        let dir = std::env::temp_dir().join("inverso-engine-session-exposure");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let photo = dir.join("photo.tif");
        let options = ExportOptions::default();
        inverso_io::export(&gradient_positive(24, 16), &options, None, &photo, &[]).unwrap();
        let session = PrintSession::new("engine", vec![SessionPhoto::new(photo)]);
        let job = ExportJob {
            folder: dir.join("out"),
            ..ExportJob::default()
        };
        let brightness = |image: &LinearImage| image.data().iter().sum::<f32>();
        // Each operation runs with an empty photo cache, so it loads the file.
        let run_all = |measurements: &PhotoMeasurements| {
            let engine = SessionEngine {
                measurements: measurements.clone(),
                ..SessionEngine::default()
            };
            let cancel = AtomicBool::new(false);
            let thumbnail = Mutex::new(0.0);
            engine
                .render_thumbnails(
                    &session,
                    &[0],
                    24,
                    |_| {},
                    &cancel,
                    |_, image| {
                        *thumbnail.lock().unwrap() = brightness(&image.unwrap());
                    },
                )
                .unwrap();
            let view = engine
                .view(&session, 0, RenderSize::Full, LutSize::Draft)
                .unwrap();
            let report = engine
                .export(&session, &[0], &job, |_| {}, &cancel)
                .unwrap();
            let file = inverso_io::decode(&report.written[0]).unwrap();
            [
                thumbnail.into_inner().unwrap(),
                brightness(&view.render()),
                brightness(&file.camera_image.image),
            ]
        };
        let measurements = PhotoMeasurements::default();
        let measured = run_all(&measurements);
        assert_eq!(measurements.lock().len(), 1);

        // A new measurement would not have this change.
        for measured in measurements.lock().values_mut() {
            measured.auto_exposure += 1.0;
        }

        for (before, after) in measured.into_iter().zip(run_all(&measurements)) {
            assert!(after > before * 1.05, "{before} {after}");
        }
    }
}
